import { Buffer } from 'buffer';
import {
  Connection, ComputeBudgetProgram, PublicKey, SystemProgram, TransactionInstruction,
  TransactionMessage, VersionedTransaction,
} from '@solana/web3.js';

export const LOSSLE = new PublicKey(Buffer.from('4eebf072c461b6fa82df81720b75d94b0a0196488f4eae3d4600cb89b46a9116', 'hex'));
export const PHOENIX = new PublicKey('EtrnLzgbS7nMMy5fbD42kXiUzGg8XQzJ972Xtk1cjWih');
export const LOG = new PublicKey('GdxfTLSsdSY37G6fZoYtdGDSfgFnbT2EmRpuePZxWShS');
export const CONFIG = new PublicKey('2zskx2iyCvb6Stg7RBZkt1f6MrF4dpYtMG3yMvKwqtUZ');
export const HAWKEYE = new PublicKey('RiSeVw3ZjNfsaXPRb4mgaqYaEEt41pNNJoDvVh7pgQj');
export const LIMIT_FIELDS = ['shallowLots', 'totalLots', 'shallowLoss', 'totalLoss', 'floorTicks', 'minLots', 'minGain'] as const;
export const POLICY_SIZE = 330;
export const U64_MAX = (1n << 64n) - 1n;

export type Limits = { expirySlot: bigint; deepBps: number; triggerBps: number } & Record<typeof LIMIT_FIELDS[number], bigint>;
export type Margin = { equity: bigint; maintenance: bigint; liquidatable: boolean };
export type Venue = { trader: PublicKey; assets: PublicKey; book: PublicKey; spline: PublicKey; index: PublicKey; active: PublicKey };

export function network(endpoint: string): Connection {
  const url = new URL(endpoint);
  if (url.protocol !== 'http:' || !['127.0.0.1', '[::1]', 'localhost'].includes(url.hostname) || url.username || url.password) {
    throw new Error('Use a plain HTTP loopback RPC endpoint. Public sends are not supported.');
  }
  return new Connection(url.toString(), { commitment: 'confirmed', disableRetryOnRateLimit: true });
}

export function parseVenue(input: unknown): Venue {
  if (!input || typeof input !== 'object') throw new Error('Missing venue accounts');
  const fields = ['trader', 'assets', 'book', 'spline', 'index', 'active'] as const;
  const result = {} as Venue;
  for (const field of fields) {
    const value = (input as Record<string, unknown>)[field];
    if (typeof value !== 'string') throw new Error(`Missing ${field} address`);
    result[field] = new PublicKey(value);
  }
  return result;
}

export function derivePolicy(trader: PublicKey) {
  return PublicKey.findProgramAddressSync([Buffer.from('lossle-policy-v1'), trader.toBuffer()], LOSSLE)[0];
}

export function parseLimits(input: FormData | Record<string, unknown>, slot: bigint): Limits {
  const field = (name: string) => input instanceof FormData ? input.get(name) : input[name];
  const unsigned = (name: string) => {
    const raw = field(name);
    if (typeof raw !== 'string' || !/^\d{1,20}$/.test(raw)) throw new Error(`${name}: enter a whole nonnegative number`);
    const value = BigInt(raw);
    if (value > U64_MAX) throw new Error(`${name}: exceeds native units`);
    return value;
  };
  const limits = {
    expirySlot: unsigned('expirySlot'), deepBps: Number(unsigned('deepBps')), triggerBps: Number(unsigned('triggerBps')),
    ...Object.fromEntries(LIMIT_FIELDS.map((name) => [name, unsigned(name)])),
  } as Limits;
  if (limits.expirySlot <= slot || limits.deepBps <= 10_000 || limits.triggerBps <= limits.deepBps || limits.triggerBps > 65_535) throw new Error('Use a future expiry and ascending bands above maintenance.');
  if (limits.minLots < 1n || limits.minLots > limits.shallowLots || limits.totalLots - limits.shallowLots < limits.minLots || limits.shallowLoss > limits.totalLoss || limits.floorTicks < 1n || limits.minGain < 1n) throw new Error('Limits must leave the minimum fill available in both tranches and a nonzero price and gain floor.');
  return limits;
}

export function encode(tag: 0 | 1 | 2, revision: bigint, limits?: Limits) {
  if ((tag === 0) !== Boolean(limits)) throw new Error('Only arm takes mandate limits');
  const data = Buffer.alloc(limits ? 77 : 9);
  data.writeUInt8(tag);
  data.writeBigUInt64LE(revision, 1);
  if (limits) {
    data.writeBigUInt64LE(limits.expirySlot, 9);
    data.writeUInt16LE(limits.deepBps, 17);
    data.writeUInt16LE(limits.triggerBps, 19);
    LIMIT_FIELDS.forEach((key, index) => data.writeBigUInt64LE(limits[key], 21 + index * 8));
  }
  return data;
}

export function decodePolicy(data: Uint8Array) {
  const bytes = Buffer.from(data);
  if (bytes.length !== POLICY_SIZE || bytes.toString('ascii', 0, 8) !== 'LOSSLE01') throw new Error('Unsupported mandate codec');
  const key = (start: number) => new PublicKey(bytes.subarray(start, start + 32));
  const u64 = (start: number) => bytes.readBigUInt64LE(start);
  const limit = {
    expirySlot: u64(178), deepBps: bytes.readUInt16LE(186), triggerBps: bytes.readUInt16LE(188),
    ...Object.fromEntries(LIMIT_FIELDS.map((name, index) => [name, u64(190 + index * 8)])),
  } as Limits;
  const status = (['Armed', 'Reserved', 'Consumed', 'Revoked'] as const)[bytes[246]];
  const stage = (['Shallow', 'Deep'] as const)[bytes[271]];
  if (!status || !stage || bytes[288] > 1 || bytes[305] > 1) throw new Error('Unknown policy state');
  const margin = (start: number): Margin => ({ equity: bytes.readBigInt64LE(start), maintenance: u64(start + 8), liquidatable: Boolean(bytes[start + 16]) });
  return {
    revision: u64(8), owner: key(16), trader: key(48), market: key(80), previousDelegate: key(112),
    witness: { traderSequence: u64(144), solGeneration: bytes[152], btcGeneration: bytes[153], solLots: u64(154), btcLots: u64(162), solTradeSequence: u64(170) },
    limit, status, usedLots: u64(247), usedLoss: u64(255),
    lastFill: { slot: u64(263), stage, before: margin(272), after: margin(289), lots: u64(306), loss: u64(314), gain: u64(322) },
  };
}

export type Policy = ReturnType<typeof decodePolicy>;

export function stageFor(policy: Policy, margin: Margin, slot: bigint) {
  if (policy.status !== 'Armed' && policy.status !== 'Reserved') return policy.status;
  if (slot >= policy.limit.expirySlot) return 'Expired';
  if (margin.liquidatable || margin.maintenance === 0n || margin.equity <= margin.maintenance) return 'Below maintenance';
  const equityBps = margin.equity * 10_000n;
  if (equityBps >= margin.maintenance * BigInt(policy.limit.triggerBps)) return 'Above trigger';
  if (equityBps < margin.maintenance * BigInt(policy.limit.deepBps)) return 'Deep';
  if (policy.status === 'Reserved') return 'Waiting for deep';
  return 'Shallow';
}

export function availableLots(policy: Policy, stage: 'Shallow' | 'Deep') {
  const positionCap = policy.witness.solLots - 1n - (stage === 'Shallow' ? policy.limit.minLots : 0n);
  const budget = stage === 'Shallow' ? policy.limit.shallowLots : policy.limit.totalLots - policy.usedLots;
  return positionCap < 0n ? 0n : positionCap < budget ? positionCap : budget;
}

export function mandateInstruction(actor: PublicKey, venue: Venue, tag: 0 | 1 | 2, revision: bigint, detail?: Limits | PublicKey) {
  if (tag === 2) {
    if (!(detail instanceof PublicKey)) throw new Error('Missing previous position delegate');
    return disarmInstruction(actor, venue.trader, revision, detail);
  }
  const meta = (pubkey: PublicKey, isWritable = false, isSigner = false) => ({ pubkey, isWritable, isSigner });
  const keys = [meta(actor, true, true), meta(derivePolicy(venue.trader), true), meta(venue.trader, true)];
  if (tag === 0) keys.push(meta(SystemProgram.programId));
  keys.push(meta(PHOENIX), meta(LOG), meta(CONFIG, tag === 1));
  const stop = (assetId: bigint) => {
    const asset = Buffer.alloc(8);
    asset.writeBigUInt64LE(assetId);
    return PublicKey.findProgramAddressSync([Buffer.from('stoploss'), venue.trader.toBytes(), asset], PHOENIX)[0];
  };
  keys.push(meta(HAWKEYE), ...[venue.assets, venue.book, venue.spline].map((key) => meta(key, tag === 1)), meta(stop(2n)), meta(stop(0n)), meta(venue.index, tag === 1), meta(venue.active, tag === 1));
  return new TransactionInstruction({ programId: LOSSLE, keys, data: encode(tag, revision, tag === 0 ? detail as Limits : undefined) });
}

export function disarmInstruction(owner: PublicKey, trader: PublicKey, revision: bigint, previousDelegate: PublicKey) {
  const keys = [owner, derivePolicy(trader), trader, PHOENIX, LOG, CONFIG, previousDelegate]
    .map((pubkey, index) => ({ pubkey, isWritable: index < 3, isSigner: index === 0 }));
  return new TransactionInstruction({ programId: LOSSLE, keys, data: encode(2, revision) });
}

export function approvedExecutionInstruction(keeper: PublicKey, owner: PublicKey, venue: Venue, revision: bigint, approvedTradeSequence: bigint) {
  if (keeper.equals(owner)) throw new Error('Use separate owner and keeper signers');
  const instruction = mandateInstruction(keeper, venue, 1, revision);
  const data = Buffer.alloc(17);
  data[0] = 3;
  data.writeBigUInt64LE(revision, 1);
  data.writeBigUInt64LE(approvedTradeSequence, 9);
  instruction.data = data;
  instruction.keys.push({ pubkey: owner, isWritable: false, isSigner: true });
  return instruction;
}

export function transactionFor(payer: PublicKey, instruction: TransactionInstruction, blockhash: string) {
  const message = new TransactionMessage({ payerKey: payer, recentBlockhash: blockhash, instructions: [ComputeBudgetProgram.setComputeUnitLimit({ units: 1_100_000 }), instruction] }).compileToLegacyMessage();
  const transaction = new VersionedTransaction(message);
  if (transaction.serialize().length > 1232) throw new Error('Transaction exceeds wire limit');
  return transaction;
}

export async function buildTransaction(connection: Connection, payer: PublicKey, instruction: TransactionInstruction, minContextSlot?: number) {
  const block = await connection.getLatestBlockhash({ commitment: 'confirmed', minContextSlot });
  const transaction = transactionFor(payer, instruction, block.blockhash);
  const simulation = await connection.simulateTransaction(transaction, { commitment: 'confirmed', sigVerify: false, minContextSlot });
  return { block, message: transaction.message, transaction, simulation };
}

export function base58(bytes: Uint8Array) {
  const alphabet = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz';
  let encoded = '';
  let value = BigInt(`0x${Buffer.from(bytes).toString('hex') || '0'}`);
  while (value) { encoded = alphabet[Number(value % 58n)] + encoded; value /= 58n; }
  for (const byte of bytes) { if (byte !== 0) break; encoded = '1' + encoded; }
  return encoded;
}

export function errorLabel(error: unknown): string {
  const labels = ['Revision changed', 'Incorrect authority', 'Rule inactive', 'Expired', 'Invalid limits', 'Unsupported account', 'Delegate changed', 'Position changed', 'Below maintenance', 'Above trigger', 'Stage already used', 'Position too small', 'Invalid fill', 'Health ratio did not improve', 'Cushion gain too small', 'Collateral debit exceeded cap', 'Arithmetic bounds', 'Venue data invalid', 'SOL or BTC mark is stale or future-dated'];
  if (error && typeof error === 'object' && 'InstructionError' in error && Array.isArray(error.InstructionError)) {
    const detail = error.InstructionError[1];
    if (detail && typeof detail.Custom === 'number' && labels[detail.Custom - 6000]) return labels[detail.Custom - 6000];
  }
  return typeof error === 'string' ? error : JSON.stringify(error);
}
