import { readFile } from 'node:fs/promises';
import { setTimeout as sleep } from 'node:timers/promises';
import { Keypair, type Connection } from '@solana/web3.js';
import { readApproval } from '../shared/approval';
import { base58, buildTransaction, errorLabel, mandateInstruction, network, parseVenue, stageFor, type Venue } from '../shared/mandate';
import { observe } from '../shared/observe';

const MAX_POLLS = 120;
const MAX_RETRIES = 3;
const MAX_AGE_SLOTS = 32;
const MAX_FEES = 100_000;

function output(status: string, extra: Record<string, unknown> = {}) {
  console.log(JSON.stringify({ timestamp: new Date().toISOString(), status, ...extra }, (_name, value) => typeof value === 'bigint' ? value.toString() : value));
}

function observationStale(current: Awaited<ReturnType<typeof observe>>, slot: number) {
  return current.markSlot > BigInt(slot) || slot - Math.min(current.slot, current.healthSlot, current.quoteSlot, current.marketSlot, Number(current.markSlot)) > MAX_AGE_SLOTS;
}

async function submitApproval(connection: Connection, venue: Venue, payer: Keypair, path: string) {
  const [file, current] = await Promise.all([readFile(path, 'utf8'), observe(connection, venue, payer.publicKey)]);
  if (!current.policy || !current.delegated || current.owner.equals(payer.publicKey)) throw new Error('An active mandate and distinct keeper are required.');
  if (observationStale(current, await connection.getSlot('confirmed'))) throw new Error('Stale observation; refresh before seeking approval.');
  const transaction = readApproval(file, payer.publicKey, current.owner, venue, current.policy.revision, current.tradeSequence);
  const blockhash = transaction.message.recentBlockhash;
  if (!(await connection.isBlockhashValid(blockhash, { commitment: 'confirmed', minContextSlot: current.marketSlot })).value) throw new Error('Approval blockhash expired. Obtain a new owner signature.');
  const simulation = await connection.simulateTransaction(transaction, { sigVerify: false, commitment: 'confirmed', minContextSlot: Math.max(current.slot, current.healthSlot, current.quoteSlot, current.marketSlot) });
  if (simulation.value.err) throw new Error(`Approval not submitted: ${errorLabel(simulation.value.err)}`);
  const fee = (await connection.getFeeForMessage(transaction.message, 'confirmed')).value;
  if (fee === null || fee > MAX_FEES || fee > await connection.getBalance(payer.publicKey, 'confirmed')) throw new Error('Local fee allowance exhausted.');
  transaction.sign([payer]);
  const signature = base58(transaction.signatures[0]);
  const returned = await connection.sendRawTransaction(transaction.serialize(), { maxRetries: 3, preflightCommitment: 'confirmed', minContextSlot: simulation.context.slot });
  if (returned !== signature) throw new Error('RPC returned a different transaction signature');
  output('Approved; submitted, not confirmed', { signature, fee });
  for (let poll = 0; poll < MAX_POLLS; poll += 1) {
    const status = (await connection.getSignatureStatuses([signature], { searchTransactionHistory: true })).value[0];
    if (status?.confirmationStatus === 'confirmed' || status?.confirmationStatus === 'finalized') {
      if (status.err) throw new Error(`Approved attempt rejected on chain (${signature}): ${errorLabel(status.err)}`);
      output('Approved execution confirmed', { signature });
      return;
    }
    if (!status && !(await connection.isBlockhashValid(blockhash, { commitment: 'confirmed' })).value) break;
    await sleep(1500);
  }
  throw new Error(`Approval confirmation not observed (${signature}). Check this signature before retrying.`);
}

async function run() {
  const [configFile, ...flags] = process.argv.slice(2);
  const approved = flags[0] === '--submit-approved' && flags.length === 2;
  if (!configFile || (!approved && flags.some((flag) => !['--send-local', '--once'].includes(flag)))) throw new Error('Usage: npm run keeper -- <local-config.json> [--once] [--send-local] | --submit-approved <approval.json>');
  const config = JSON.parse(await readFile(configFile, 'utf8'));
  const connection = network(config.rpc ?? 'http://127.0.0.1:8899');
  const venue = parseVenue(config);
  const secret: unknown = JSON.parse(await readFile(config.keeperKeypair, 'utf8'));
  if (!Array.isArray(secret) || secret.length !== 64 || secret.some((byte) => !Number.isInteger(byte) || byte < 0 || byte > 255)) throw new Error('Invalid local fee payer keypair format');
  const payer = Keypair.fromSecretKey(Uint8Array.from(secret));
  if (approved) return submitApproval(connection, venue, payer, flags[1]);
  const send = flags.includes('--send-local');
  const complete = new Set<string>();
  const attempts = new Map<string, number>();
  let remaining = MAX_FEES;
  let pending: { signature: string; lastValidBlockHeight: number; key: string } | undefined;
  for (let poll = 0; poll < (flags.includes('--once') ? 1 : MAX_POLLS); poll += 1) {
    try {
      if (pending) {
        const value = (await connection.getSignatureStatuses([pending.signature], { searchTransactionHistory: true })).value[0];
        if (value && (value.err || value.confirmationStatus === 'confirmed' || value.confirmationStatus === 'finalized')) {
          output(value.err ? 'Rejected on chain' : 'Confirmed', { signature: pending.signature, ...(value.err ? { reason: errorLabel(value.err) } : {}) });
          if (!value.err) complete.add(pending.key);
          pending = undefined;
        } else if (await connection.getBlockHeight('confirmed') > pending.lastValidBlockHeight) {
          output('Expired without confirmation', { signature: pending.signature });
          pending = undefined;
        }
      }
      if (!pending) {
        const current = await observe(connection, venue, payer.publicKey);
        const { policy } = current;
        const slot = await connection.getSlot('confirmed');
        if (current.owner.equals(payer.publicKey) || current.delegate.equals(payer.publicKey)) throw new Error('Keeper key must not be the owner or native position delegate');
        if (!policy || !current.delegated) {
          output(policy ? 'Native delegate not installed' : 'No mandate');
        } else if (observationStale(current, slot)) {
          output('Stale observation', { slot, quoteSlot: current.quoteSlot, markSlot: current.markSlot });
        } else {
          const stage = stageFor(policy, current.margin, BigInt(slot));
          const key = `${current.address}:${policy.revision}:${stage}`;
          if (stage !== 'Shallow' && stage !== 'Deep') output(stage, { revision: policy.revision });
          else if (current.bid === null || current.bid < policy.limit.floorTicks) output('Skipped: bid below signed floor');
          else if (!complete.has(key) && (attempts.get(key) ?? 0) < MAX_RETRIES) {
            const plan = await buildTransaction(connection, payer.publicKey, mandateInstruction(payer.publicKey, venue, 1, policy.revision), Math.max(current.healthSlot, current.quoteSlot, current.marketSlot));
            if (plan.simulation.value.err) {
              output('Skipped: simulation rejected', { stage, reason: errorLabel(plan.simulation.value.err), uncommitted: true });
            } else if (!send) {
              output('Simulation passed; no send', { stage, units: plan.simulation.value.unitsConsumed, uncommitted: true });
              complete.add(key);
            } else {
              const fee = (await connection.getFeeForMessage(plan.message, 'confirmed')).value;
              if (fee === null || fee > remaining || fee > await connection.getBalance(payer.publicKey, 'confirmed')) throw new Error('Local fee allowance exhausted');
              plan.transaction.sign([payer]);
              attempts.set(key, (attempts.get(key) ?? 0) + 1);
              remaining -= fee;
              const signature = base58(plan.transaction.signatures[0]);
              pending = { signature, lastValidBlockHeight: plan.block.lastValidBlockHeight, key };
              const returned = await connection.sendRawTransaction(plan.transaction.serialize(), { maxRetries: 3, preflightCommitment: 'confirmed', minContextSlot: plan.simulation.context.slot });
              if (returned !== signature) throw new Error('RPC returned a different transaction signature');
              output('Submitted; not confirmed', { stage, signature, fee });
            }
          } else output('Stage already handled or retry limit reached', { stage });
        }
      }
    } catch (error) {
      output('Offline or refused; re-read confirmed state before retry', { reason: error instanceof Error ? error.message : String(error) });
    }
    if (!flags.includes('--once') && poll + 1 < MAX_POLLS) await sleep(1500);
  }
}

run().catch((error: Error) => { console.error(error.message); process.exitCode = 1; });
