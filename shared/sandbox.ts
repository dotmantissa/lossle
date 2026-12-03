import { Buffer } from 'buffer';
import { Connection, PublicKey, SystemProgram, TransactionInstruction } from '@solana/web3.js';
import { decodePolicy, encode, POLICY_SIZE, type Limits } from './mandate';

export const SANDBOX_PROGRAM = new PublicKey('5CGk4mJrKXwdngy4kMrvK1eijGdy2wLJC7zPfw4xefZj');
export const DEVNET_RPC = 'https://api.devnet.solana.com';
const DEVNET_GENESIS = 'EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG';
const FIXTURE_HEADER = 73;

export type SandboxCommand = { action: 'initialize' }
  | { action: 'arm'; revision: bigint; limits: Limits }
  | { action: 'execute' | 'disarm' | 'thin'; revision: bigint };

function nonceBytes(nonce: bigint) {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64LE(nonce);
  return bytes;
}

export function sandboxAddress(owner: PublicKey, nonce: bigint) {
  return PublicKey.findProgramAddressSync([Buffer.from('lossle-sandbox-v1'), owner.toBuffer(), nonceBytes(nonce)], SANDBOX_PROGRAM)[0];
}

export function sandboxInstruction(actor: PublicKey, owner: PublicKey, nonce: bigint, command: SandboxCommand) {
  const setup = command.action === 'initialize';
  const keys = [
    { pubkey: actor, isSigner: true, isWritable: setup },
    { pubkey: sandboxAddress(owner, nonce), isSigner: false, isWritable: true },
  ];
  let data: Buffer;
  if (setup) {
    if (!actor.equals(owner)) throw new Error('The fixture owner must initialize it');
    keys.push({ pubkey: SystemProgram.programId, isSigner: false, isWritable: false });
    data = Buffer.concat([Buffer.from([0]), nonceBytes(nonce)]);
  } else if (command.action === 'arm') {
    data = encode(0, command.revision, command.limits);
    data[0] = 1;
  } else {
    data = Buffer.concat([Buffer.from([{ execute: 2, disarm: 3, thin: 4 }[command.action]]), nonceBytes(command.revision)]);
  }
  return new TransactionInstruction({ programId: SANDBOX_PROGRAM, keys, data });
}

export async function sandboxDevnet(endpoint = DEVNET_RPC) {
  const url = new URL(endpoint);
  if (url.protocol !== 'https:' || url.username || url.password) throw new Error('Use an HTTPS devnet RPC');
  const connection = new Connection(endpoint, 'confirmed');
  if (await connection.getGenesisHash() !== DEVNET_GENESIS) throw new Error('Wrong cluster: expected Solana devnet');
  const program = await connection.getAccountInfo(SANDBOX_PROGRAM, 'finalized');
  if (!program?.executable) throw new Error(`Sandbox is not deployed at ${SANDBOX_PROGRAM.toBase58()} on devnet`);
  return connection;
}

export async function readSandbox(connection: Connection, owner: PublicKey, nonce: bigint) {
  const address = sandboxAddress(owner, nonce);
  const account = await connection.getAccountInfo(address, 'confirmed');
  if (!account) return null;
  const bytes = Buffer.from(account.data);
  if (!account.owner.equals(SANDBOX_PROGRAM) || bytes.length !== FIXTURE_HEADER + POLICY_SIZE
    || bytes.toString('ascii', 0, 8) !== 'LOSSLAB1' || !new PublicKey(bytes.subarray(8, 40)).equals(owner)
    || bytes.readBigUInt64LE(40) !== nonce || bytes[72] > 1) throw new Error('Invalid sandbox account');
  const policy = bytes[72] ? decodePolicy(bytes.subarray(FIXTURE_HEADER)) : null;
  if (policy && (!policy.owner.equals(owner) || !policy.trader.equals(address) || !policy.market.equals(address))) {
    throw new Error('Invalid sandbox policy linkage');
  }
  return { address, depth: bytes.readBigUInt64LE(48), lots: bytes.readBigUInt64LE(56), sequence: bytes.readBigUInt64LE(64), policy };
}
