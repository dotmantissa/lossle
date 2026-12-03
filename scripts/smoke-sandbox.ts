import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { setTimeout } from 'node:timers/promises';
import { Connection, Keypair, Transaction, type TransactionInstruction } from '@solana/web3.js';
import { network, type Limits } from '../shared/mandate';
import { readSandbox, SANDBOX_PROGRAM, sandboxAddress, sandboxDevnet, sandboxInstruction, type SandboxCommand } from '../shared/sandbox';

const [ownerFile, keeperFile, ...extra] = process.argv.slice(2);
if (!ownerFile || !keeperFile || extra.length > 1 || (extra[0] && !extra[0].startsWith('--local='))) {
  throw new Error('Usage: npx tsx scripts/smoke-sandbox.ts <owner-keypair> <keeper-keypair> [--local=http://127.0.0.1:8898]');
}
const loopback = extra[0]?.slice('--local='.length);
const connection = loopback ? network(loopback) : await sandboxDevnet();
const signer = async (path: string) => Keypair.fromSecretKey(Uint8Array.from(JSON.parse(await readFile(path, 'utf8'))));
const [owner, keeper] = await Promise.all([signer(ownerFile), signer(keeperFile)]);
assert(!owner.publicKey.equals(keeper.publicKey), 'Use different owner and keeper wallets');
assert((await connection.getAccountInfo(SANDBOX_PROGRAM))?.executable, 'Sandbox program missing');

async function settle(rpc: Connection, payer: Keypair, instruction: TransactionInstruction, customFailure?: number) {
  const recent = await rpc.getLatestBlockhash('confirmed');
  const transaction = new Transaction({ feePayer: payer.publicKey, ...recent }).add(instruction);
  transaction.sign(payer);
  const signature = await rpc.sendRawTransaction(transaction.serialize(), {
    preflightCommitment: 'confirmed', skipPreflight: customFailure !== undefined, maxRetries: 8,
  });
  for (let attempt = 0; attempt < 90; attempt++) {
    const result = await rpc.getSignatureStatus(signature, { searchTransactionHistory: true });
    if (result.value?.confirmationStatus === 'finalized' || (loopback && result.value?.confirmationStatus === 'confirmed')) {
      const expected = customFailure === undefined ? null : { InstructionError: [0, { Custom: customFailure }] };
      assert.deepEqual(result.value.err, expected, signature);
      return signature;
    }
    await setTimeout(1_000);
  }
  throw new Error(`Timed out confirming ${signature}`);
}

async function run(thin: boolean) {
  const nonce = randomBytes(8).readBigUInt64LE();
  const address = sandboxAddress(owner.publicKey, nonce);
  const instruction = (payer: Keypair, command: SandboxCommand) => sandboxInstruction(payer.publicKey, owner.publicKey, nonce, command);
  const send = (payer: Keypair, command: SandboxCommand, failure?: number) => settle(connection, payer, instruction(payer, command), failure);
  const initialize = await send(owner, { action: 'initialize' });
  const limits: Limits = {
    expirySlot: BigInt(await connection.getSlot('confirmed')) + 2_000n, deepBps: 11_500, triggerBps: 13_000,
    shallowLots: 3_000n, totalLots: 6_000n, shallowLoss: 10_000_000n, totalLoss: 20_000_000n,
    floorTicks: 149_500n, minLots: 3_000n, minGain: 128_981_125n,
  };
  const arm = await send(owner, { action: 'arm', revision: 0n, limits });
  const wrongOwnerExecute = await send(owner, { action: 'execute', revision: 1n }, 6001);
  const wrongKeeperRevoke = await send(keeper, { action: 'disarm', revision: 1n }, 6001);
  const reduceDepth = thin ? await send(owner, { action: 'thin', revision: 1n }) : undefined;
  const before = await connection.getAccountInfo(address);
  assert(before);
  const execute = await send(keeper, { action: 'execute', revision: 1n }, thin ? 6014 : undefined);
  const observed = await readSandbox(connection, owner.publicKey, nonce);
  assert(observed?.policy);
  let rollback: { before: string; after: string; attemptedFill: true } | undefined;
  if (thin) {
    const after = await connection.getAccountInfo(address);
    assert(after && after.data.equals(before.data), 'Rejected synthetic fill must leave fixture bytes unchanged');
    const failed = await connection.getTransaction(execute, { commitment: 'confirmed', maxSupportedTransactionVersion: 0 });
    assert(failed?.meta?.logMessages?.some((log) => log.includes('synthetic fill before settlement')));
    assert.equal(observed.policy.status, 'Armed');
    const hash = (data: Uint8Array) => createHash('sha256').update(data).digest('hex');
    rollback = { before: hash(before.data), after: hash(after.data), attemptedFill: true };
  } else {
    assert.equal(observed.lots, 3_000n);
    assert.equal(observed.policy.status, 'Consumed');
    assert.equal(observed.policy.lastFill.lots, 4_000n);
    assert.equal(observed.policy.lastFill.gain, 147_407_000n);
  }
  const disarm = await send(owner, { action: 'disarm', revision: 1n });
  const revoked = await readSandbox(connection, owner.publicKey, nonce);
  assert.equal(revoked?.policy?.status, 'Revoked');
  assert.equal(revoked?.policy?.revision, 2n);
  return {
    fixture: address.toBase58(), nonce: nonce.toString(), initialize, arm, wrongOwnerExecute, wrongKeeperRevoke, reduceDepth, execute, disarm,
    keptLots: observed.policy.lastFill.lots.toString(), gainQuoteLots: observed.policy.lastFill.gain.toString(), rollback,
  };
}

console.log(JSON.stringify({
  cluster: loopback ? 'local validator' : 'solana devnet', venue: 'synthetic (not Phoenix)', program: SANDBOX_PROGRAM.toBase58(),
  owner: owner.publicKey.toBase58(), keeper: keeper.publicKey.toBase58(), clean: await run(false), adverse: await run(true),
}, null, 2));
