import { Buffer } from 'buffer';
import { PublicKey, Transaction, VersionedTransaction } from '@solana/web3.js';
import { approvedExecutionInstruction, transactionFor, type Venue } from './mandate';

export function approvalFile(signed: VersionedTransaction, reviewedMessage: Uint8Array) {
  if (!Buffer.from(signed.message.serialize()).equals(Buffer.from(reviewedMessage))) throw new Error('Wallet changed the reviewed transaction.');
  return JSON.stringify({ version: 1, transaction: Buffer.from(signed.serialize()).toString('base64') });
}

export function readApproval(file: string, keeper: PublicKey, owner: PublicKey, venue: Venue, revision: bigint, sequence: bigint) {
  if (file.length > 2048) throw new Error('Approval file exceeds expected size.');
  const request: unknown = JSON.parse(file);
  if (!request || typeof request !== 'object' || !('version' in request) || request.version !== 1 || !('transaction' in request) || typeof request.transaction !== 'string') throw new Error('Invalid Lossle approval file.');
  const bytes = Buffer.from(request.transaction, 'base64');
  if (bytes.length > 1232) throw new Error('Approval transaction exceeds wire limit.');
  const signed = VersionedTransaction.deserialize(bytes);
  const canonical = transactionFor(keeper, approvedExecutionInstruction(keeper, owner, venue, revision, sequence), signed.message.recentBlockhash);
  if (!Buffer.from(canonical.message.serialize()).equals(Buffer.from(signed.message.serialize()))) throw new Error('Approval does not match the current mandate, market sequence, and keeper.');
  if (signed.signatures[0].some(Boolean) || !signed.signatures[1]?.some(Boolean) || !Transaction.from(bytes).verifySignatures(false)) throw new Error('Approval must contain a valid owner signature and no keeper signature.');
  return signed;
}
