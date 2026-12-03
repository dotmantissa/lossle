import assert from 'node:assert/strict';
import test from 'node:test';
import { CONFIG, POLICY_SIZE, base58, decodePolicy, encode, network, parseLimits, stageFor } from '../shared/mandate';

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
