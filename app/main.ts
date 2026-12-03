/// <reference types="vite/client" />
import { PublicKey, type Connection, type VersionedTransaction } from '@solana/web3.js';
import { buildTransaction, errorLabel, mandateInstruction, network, parseLimits, parseVenue, stageFor, type Limits, type Venue } from '../shared/mandate';
import { observe, readMandate } from '../shared/observe';
import './style.css';

type Wallet = { connect(): Promise<{ publicKey: PublicKey }>; signTransaction(transaction: VersionedTransaction): Promise<VersionedTransaction> };
const element = <Target extends HTMLElement>(id: string) => document.getElementById(id) as Target;
const connectionForm = element<HTMLFormElement>('connection');
const limitsForm = element<HTMLFormElement>('limits');
const review = element<HTMLButtonElement>('review');
const revoke = element<HTMLButtonElement>('revoke');
const signArm = element<HTMLButtonElement>('arm');
const reviewPanel = element('review-panel');
const notice = element('notice');
const rpc = { connection: null as Connection | null, venue: null as Venue | null };
let observed: Awaited<ReturnType<typeof observe>> | null = null;
let reviewed: Limits | null = null;
let busy = false;
let reading = false;
let connectionRevision = 0;

function facts(target: HTMLElement, rows: [string, unknown][]) {
  target.replaceChildren(...rows.map(([label, value]) => {
    const row = document.createElement('div');
    const term = document.createElement('dt');
    const detail = document.createElement('dd');
    term.textContent = label;
    detail.textContent = String(value ?? '—');
    row.append(term, detail);
    return row;
  }));
}

const pct = (basis: bigint | number) => `${(Number(basis) / 100).toFixed(2)}%`;
function watchState() {
  review.disabled = busy || !observed || Boolean(observed.policy && observed.policy.status !== 'Revoked');
  revoke.disabled = busy || !observed?.policy || observed.policy.status === 'Revoked';
  signArm.disabled = busy || !reviewed;
}

function render() {
  if (!observed) { watchState(); return; }
  const { policy, margin, slot, healthSlot, quoteSlot, markSlot, delegated, bid } = observed;
  const stage = policy ? stageFor(policy, margin, BigInt(healthSlot)) : null;
  const stale = Math.max(slot, healthSlot, quoteSlot) - Number(markSlot) > 32;
  const status = !policy ? 'No mandate' : policy.status === 'Revoked' || policy.status === 'Consumed' || stage === 'Expired' ? stage : !delegated ? 'Awaiting delegation / delegate rotated' : stale ? 'Watcher stale' : stage === 'Shallow' || stage === 'Deep' ? `${stage} band · eligible` : stage;
  element('status').textContent = status;
  element('observed').textContent = `Confirmed state slot ${slot} · margin slot ${healthSlot} · quote slot ${quoteSlot} · mark updated ${markSlot}.`;
  if (policy) {
    element('deep-band').textContent = `< ${pct(policy.limit.deepBps)}`;
    element('shallow-band').textContent = `< ${pct(policy.limit.triggerBps)}`;
    element('wait-band').textContent = `≥ ${pct(policy.limit.triggerBps)}`;
  }
  facts(element('facts'), [
    ['Observed health', margin.maintenance > 0n ? pct((margin.equity * 10_000n) / margin.maintenance) : 'No maintenance'],
    ['Best bid · ticks', bid], ['Native position delegate', observed.delegate.toBase58()],
    ['Used / remaining', policy ? `${policy.usedLots} / ${policy.limit.totalLots - policy.usedLots} base lots` : null],
    ['Collateral debit', policy ? `${policy.usedLoss} / ${policy.limit.totalLoss} quote lots used` : null],
    ['Position witness', policy ? `SOL ${policy.witness.solGeneration} · BTC ${policy.witness.btcGeneration} · last SOL trade ${policy.witness.solTradeSequence}` : null],
  ]);
  const receipt = element('receipt');
  receipt.textContent = policy?.lastFill.lots ? `${policy.lastFill.stage} fill confirmed at slot ${policy.lastFill.slot}: ${policy.lastFill.lots} lots; +${policy.lastFill.gain} quote lots of cushion.` : '';
  watchState();
}

function clearReview() { reviewed = null; reviewPanel.hidden = true; watchState(); }
async function act(work: () => Promise<void>) {
  if (busy) return;
  busy = true;
  watchState();
  try { await work(); } catch (error) { notice.textContent = error instanceof Error ? error.message : String(error); }
  finally { busy = false; watchState(); }
}

connectionForm.addEventListener('input', () => {
  connectionRevision += 1;
  rpc.connection = null;
  rpc.venue = null;
  observed = null;
  clearReview();
  element('status').textContent = 'Not inspected';
});
connectionForm.addEventListener('submit', (event) => {
  event.preventDefault();
  void act(async () => {
    const inputs = Object.fromEntries(new FormData(connectionForm));
    const connection = network(String(inputs.rpc));
    const venue = parseVenue(inputs);
    const revision = ++connectionRevision;
    rpc.connection = connection;
    rpc.venue = venue;
    observed = null;
    clearReview();
    notice.textContent = 'Reading local Phoenix and Hawkeye state…';
    try {
      const next = await observe(connection, venue);
      if (revision !== connectionRevision) return;
      observed = next;
    }
    catch (error) { element('status').textContent = 'Offline or unsupported'; throw error; }
    const expiry = limitsForm.elements.namedItem('expirySlot') as HTMLInputElement;
    if (!expiry.value) expiry.value = String(observed.slot + 250);
    render();
    notice.textContent = 'Local state inspected. Review or revoke using the trader’s local wallet.';
  });
});

limitsForm.addEventListener('input', clearReview);
limitsForm.addEventListener('submit', (event) => {
  event.preventDefault();
  if (!observed) return;
  try {
    const limits = parseLimits(new FormData(limitsForm), BigInt(observed.slot));
    reviewed = limits;
    facts(element('signing-facts'), [
      ['Trader / market', `${rpc.venue?.trader} / ${rpc.venue?.book}`], ['Previous delegate', observed.delegate.toBase58()], ['New delegate', observed.address.toBase58()],
      ['Expected revision', observed.policy?.revision ?? 0], ['Expiry slot', limits.expirySlot],
      ['Shallow band', `${pct(limits.deepBps)} to <${pct(limits.triggerBps)}`], ['Deep band', `>100% to <${pct(limits.deepBps)}`],
      ['Shallow caps', `${limits.shallowLots} base lots / ${limits.shallowLoss} quote lots`], ['Combined caps', `${limits.totalLots} base lots / ${limits.totalLoss} quote lots`],
      ['SOL sell IOC', `Floor ${limits.floorTicks} ticks · minimum ${limits.minLots} lots · reduce-only`],
      ['Position validity', 'No more than one intervening Phoenix SOL match, including matches by other traders'],
      ['Post-fill gain', `At least ${limits.minGain} quote lots; ratio must improve; above maintenance`],
    ]);
    reviewPanel.hidden = false;
    reviewPanel.scrollIntoView({ block: 'start' });
    watchState();
  } catch (error) { notice.textContent = (error as Error).message; }
});

async function ownerWrite(tag: 0 | 2) {
  const { connection, venue } = rpc;
  const current = observed;
  const limits = reviewed;
  if (!connection || !venue || !current || (tag === 0 && !limits) || (tag === 2 && !current.policy)) throw new Error('Refresh the local account and review the action first.');
  const wallet = (window as typeof window & { solana?: Wallet }).solana;
  if (!wallet) throw new Error('Install a Solana wallet and use a dedicated local owner account.');
  const before = await readMandate(connection, venue);
  if (!before.delegate.equals(current.delegate) || before.policy?.revision !== current.policy?.revision) {
    observed = { ...current, ...before }; clearReview(); render(); throw new Error('Delegate or revision changed. Review fresh terms.');
  }
  const { publicKey } = await wallet.connect();
  if (!new PublicKey(publicKey.toString()).equals(current.owner)) throw new Error('The selected wallet is not the Phoenix trader owner.');
  const revision = current.policy?.revision ?? 0n;
  const action = mandateInstruction(current.owner, venue, tag, revision, tag === 0 ? limits! : current.policy!.previousDelegate);
  const plan = await buildTransaction(connection, current.owner, action, before.slot);
  if (plan.simulation.value.err) throw new Error(`Not submitted: ${errorLabel(plan.simulation.value.err)}`);
  const signed = await wallet.signTransaction(plan.transaction);
  const signature = await connection.sendRawTransaction(signed.serialize(), { maxRetries: 3, preflightCommitment: 'confirmed', minContextSlot: plan.simulation.context.slot });
  notice.textContent = `Submitted, not yet confirmed: ${signature}`;
  const confirmed = await connection.confirmTransaction({ signature, ...plan.block }, 'confirmed');
  if (confirmed.value.err) throw new Error(`Rejected on chain: ${errorLabel(confirmed.value.err)}`);
  observed = { ...current, ...await readMandate(connection, venue) };
  clearReview();
  render();
  notice.textContent = tag === 0 && !observed.delegated ? 'Policy exists, but native delegation is not confirmed.' : `${tag === 0 ? 'Arm' : 'Revoke'} confirmed on local RPC: ${signature}`;
}

element('cancel').addEventListener('click', clearReview);
signArm.addEventListener('click', () => void act(() => ownerWrite(0)));
revoke.addEventListener('click', () => void act(() => ownerWrite(2)));

window.setInterval(async () => {
  const { connection, venue } = rpc;
  const revision = connectionRevision;
  if (!observed || !connection || !venue || busy || reading || document.hidden) return;
  reading = true;
  try {
    const next = await observe(connection, venue);
    if (revision !== connectionRevision || busy) return;
    if (next.policy?.revision !== observed?.policy?.revision || !observed?.delegate.equals(next.delegate)) clearReview();
    observed = next;
    render();
  } catch {
    if (revision === connectionRevision) element('status').textContent = 'Watcher stale / offline';
  } finally { reading = false; }
}, 4500);

type NativeEvidence = { kind: string; wireBytes: number; tie: { lots: number; cushionGain: number; lossleCompute: number }; depthDrift: { baselineCushionGain: number; reason: string; confirmedFill: boolean; rollbackHashesUnchanged: boolean }; authority: { secondKeeperSucceeded: boolean; ownerRevoked: boolean } };
const sources = import.meta.glob<NativeEvidence>('../evidence/native.json', { eager: true, import: 'default' });
const evidence = Object.values(sources)[0];
if (evidence?.kind === 'lossle-native-litesvm-v1') {
  const panel = element('evidence-content');
  const entries = [
    ['Same fill on a clean book', `Both accepted ${evidence.tie.lots} base lots. Observed cushion gain: ${evidence.tie.cushionGain} quote lots. Lossle used ${evidence.tie.lossleCompute} compute units and ${evidence.wireBytes} wire bytes.`],
    ['Thin book: native match rolled back', `The baseline committed a ${evidence.depthDrift.baselineCushionGain}-quote-lot cushion gain. Lossle rejected the result (${evidence.depthDrift.reason}). Protocol and policy data unchanged: ${evidence.depthDrift.rollbackHashesUnchanged ? 'yes' : 'no'}. Confirmed Lossle fill: ${evidence.depthDrift.confirmedFill ? 'yes' : 'no'}.`],
    ['Separate caller and owner revoke', `Second executor succeeded: ${evidence.authority.secondKeeperSucceeded ? 'yes' : 'no'}. Owner revoked successfully: ${evidence.authority.ownerRevoked ? 'yes' : 'no'}.`],
  ];
  panel.replaceChildren(...entries.map(([title, text]) => {
    const article = document.createElement('article');
    const heading = document.createElement('h3');
    const paragraph = document.createElement('p');
    heading.textContent = title; paragraph.textContent = text;
    article.append(heading, paragraph);
    return article;
  }));
}
