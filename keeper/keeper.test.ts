import assert from 'node:assert/strict';
import test from 'node:test';
import { Keypair } from '@solana/web3.js';
import { approvalFile, readApproval } from '../shared/approval';
import { CONFIG, HAWKEYE, LOG, LOSSLE, PHOENIX, POLICY_SIZE, approvedExecutionInstruction, availableLots, base58, decodePolicy, encode, mandateInstruction, network, parseLimits, stageFor, transactionFor } from '../shared/mandate';

const example = { expirySlot: '100', deepBps: '11500', triggerBps: '13000', shallowLots: '125', totalLots: '250', shallowLoss: '250', totalLoss: '500', floorTicks: '6540', minLots: '100', minGain: '1000' };

test('codec matches Borsh layout and rejects incomplete data', () => {
  const limits = parseLimits(example, 1n);
  assert.equal(encode(0, 0n, limits).toString('hex'), '0000000000000000006400000000000000ec2cc8327d00000000000000fa00000000000000fa00000000000000f4010000000000008c190000000000006400000000000000e803000000000000');
  assert.equal(encode(1, 1n).toString('hex'), '010100000000000000');
  const record = Buffer.alloc(POLICY_SIZE);
  record.write('LOSSLE01');
  CONFIG.toBuffer().copy(record, 48);
  encode(0, 0n, limits).subarray(9).copy(record, 178);
  const policy = decodePolicy(record);
  assert.ok(policy.trader.equals(CONFIG));
  assert.deepEqual(policy.limit, limits);
  assert.throws(() => decodePolicy(record.subarray(0, -1)));
  const margin = (equity: bigint) => ({ equity, maintenance: 10_000n, liquidatable: false });
  assert.equal(stageFor(policy, margin(10_000n), 10n), 'Below maintenance');
  assert.equal(stageFor(policy, margin(11_499n), 10n), 'Deep');
  assert.equal(stageFor(policy, margin(11_500n), 10n), 'Shallow');
  assert.equal(stageFor(policy, margin(13_000n), 10n), 'Above trigger');
  assert.equal(stageFor(policy, margin(11_500n), 100n), 'Expired');
  assert.equal(availableLots({ ...policy, witness: { ...policy.witness, solLots: 225n } }, 'Shallow'), 124n);
});

test('approval only accepts the reviewed message and valid owner signature', () => {
  const owner = Keypair.generate();
  const keeper = Keypair.generate();
  const venue = { trader: HAWKEYE, assets: LOG, book: CONFIG, spline: PHOENIX, index: LOSSLE, active: LOG };
  const request = transactionFor(keeper.publicKey, approvedExecutionInstruction(keeper.publicKey, owner.publicKey, venue, 2n, 10n), CONFIG.toBase58());
  const message = request.message.serialize();
  const verify = (file: string, sequence = 10n) => readApproval(file, keeper.publicKey, owner.publicKey, venue, 2n, sequence);
  assert.throws(() => verify(approvalFile(request, message)), /valid owner signature/);
  request.sign([owner]);
  assert.deepEqual(verify(approvalFile(request, message)).signatures[1], request.signatures[1]);
  assert.throws(() => verify(approvalFile(request, message), 11n), /does not match/);
  assert.throws(() => approvalFile(request, new Uint8Array(message.length)), /Wallet changed/);
  request.sign([keeper]);
  assert.throws(() => verify(approvalFile(request, message)), /no keeper signature/);
});

test('mandates cannot spend the reserve or send to public RPC', () => {
  assert.throws(() => parseLimits({ ...example, totalLots: '200' }, 1n));
  assert.throws(() => parseLimits({ ...example, floorTicks: '18446744073709551616' }, 1n));
  assert.throws(() => network('https://api.devnet.solana.com'));
  assert.throws(() => network('http://127.0.0.1.example.com:8899'));
  assert.ok(network('http://127.0.0.1:8899'));
  assert.equal(base58(CONFIG.toBytes()), CONFIG.toBase58());
  assert.equal(base58(Uint8Array.of(0, 0, 1)), '112');
});

test('approved execution binds a snapshot and requires the owner plus keeper', () => {
  const venue = { trader: HAWKEYE, assets: LOG, book: CONFIG, spline: PHOENIX, index: LOSSLE, active: LOG };
  const execute = mandateInstruction(LOG, venue, 1, 2n);
  const approved = approvedExecutionInstruction(LOG, CONFIG, venue, 2n, 10n);
  assert.equal(approved.data.toString('hex'), '0302000000000000000a00000000000000');
  assert.deepEqual(approved.keys.slice(0, -1), execute.keys);
  assert.deepEqual(approved.keys.at(-1), { pubkey: CONFIG, isSigner: true, isWritable: false });
  assert.throws(() => approvedExecutionInstruction(LOG, LOG, venue, 2n, 10n));
});
