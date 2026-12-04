/// <reference types="vite/client" />
import { PublicKey, type Connection, type VersionedTransaction } from '@solana/web3.js';
import { buildTransaction, disarmInstruction, errorLabel, mandateInstruction, network, parseLimits, parseVenue, stageFor, type Limits, type Venue } from '../shared/mandate';
import { readMandate, readRisk } from '../shared/observe';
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
const rpc = { connection: null as Connection | null, trader: null as PublicKey | null, venue: null as Venue | null };
let observed: Awaited<ReturnType<typeof readMandate>> | null = null;
let risk: Awaited<ReturnType<typeof readRisk>> | null = null;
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
  review.disabled = busy || !risk || !observed || Boolean(observed.policy && observed.policy.status !== 'Revoked');
  revoke.disabled = busy || !observed?.policy || observed.policy.status === 'Revoked';
  signArm.disabled = busy || !risk || !reviewed;
}

function render() {
  const policy = observed?.policy;
  const margin = risk?.margin;
  const stage = policy && risk ? stageFor(policy, risk.margin, BigInt(risk.healthSlot)) : null;
  const stale = observed && risk && Math.max(observed.slot, risk.healthSlot, risk.quoteSlot) - Number(risk.markSlot) > 32;
  const status = !observed ? 'Not inspected' : !policy ? 'No mandate' : policy.status === 'Revoked' || policy.status === 'Consumed' ? policy.status : BigInt(observed.slot) >= policy.limit.expirySlot ? 'Expired' : !observed.delegated ? 'Awaiting delegation / delegate rotated' : !risk ? 'Risk view unavailable' : stale ? 'Watcher stale' : stage === 'Shallow' || stage === 'Deep' ? `${stage} band · eligible` : stage;
  element('status').textContent = status;
  element('observed').textContent = !observed ? 'Inspect confirmed policy state and Hawkeye margin.' : `Confirmed state slot ${observed.slot} · ${risk ? `margin slot ${risk.healthSlot} · quote slot ${risk.quoteSlot} · mark updated ${risk.markSlot}.` : 'Hawkeye risk view unavailable.'}`;
  element('deep-band').textContent = `< ${pct(policy?.limit.deepBps ?? 11500)}`;
  element('shallow-band').textContent = `< ${pct(policy?.limit.triggerBps ?? 13000)}`;
  element('wait-band').textContent = `≥ ${pct(policy?.limit.triggerBps ?? 13000)}`;
  facts(element('facts'), [
    ['Observed health', margin ? margin.maintenance > 0n ? pct((margin.equity * 10_000n) / margin.maintenance) : 'No maintenance' : null],
    ['Best bid · ticks', risk?.bid], ['Native position delegate', observed?.delegate.toBase58()],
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

async function refreshRisk(connection: Connection, venue: Venue, snapshot: NonNullable<typeof observed>, announce = false) {
  const revision = connectionRevision;
  const view = await readRisk(connection, venue, snapshot).then((value) => ({ value, reason: '' }), (error: unknown) => ({ value: null, reason: error instanceof Error ? error.message : String(error) }));
  if (revision !== connectionRevision || observed !== snapshot || busy) return;
  risk = view.value;
  if (!risk) clearReview();
  if (announce) notice.textContent = risk ? 'Local state inspected. Review or revoke using the trader’s local wallet.' : `Risk view unavailable. Existing mandates can still be revoked. ${view.reason}`;
  render();
}

connectionForm.addEventListener('input', () => {
  connectionRevision += 1;
  rpc.connection = null;
  rpc.trader = null;
  rpc.venue = null;
  observed = null;
  risk = null;
  clearReview();
  render();
});
connectionForm.addEventListener('submit', (event) => {
  event.preventDefault();
  void act(async () => {
    const inputs = Object.fromEntries(new FormData(connectionForm));
    const connection = network(String(inputs.rpc));
    const trader = new PublicKey(String(inputs.trader));
    const revision = ++connectionRevision;
    rpc.connection = connection;
    rpc.trader = trader;
    rpc.venue = null;
    observed = null;
    risk = null;
    clearReview();
    notice.textContent = 'Reading the local trader and mandate…';
    try {
      const next = await readMandate(connection, trader);
      if (revision !== connectionRevision) return;
      observed = next;
    }
    catch (error) { if (revision === connectionRevision) element('status').textContent = 'Offline or unsupported'; throw error; }
    const expiry = limitsForm.elements.namedItem('expirySlot') as HTMLInputElement;
    if (!expiry.value) expiry.value = String(observed.slot + 250);
    render();
    try {
      const venue = parseVenue(inputs);
      rpc.venue = venue;
      notice.textContent = 'Trader inspected. Reading Hawkeye risk; revoke does not need it.';
      void refreshRisk(connection, venue, observed, true);
    } catch (error) {
      if (revision !== connectionRevision) return;
      notice.textContent = `Risk view unavailable. Existing mandates can still be revoked. ${error instanceof Error ? error.message : String(error)}`;
    }
    render();
  });
});

limitsForm.addEventListener('input', clearReview);
limitsForm.addEventListener('submit', (event) => {
  event.preventDefault();
  if (!observed || !risk || busy) return;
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
  const { connection, trader, venue } = rpc;
  const context = connectionRevision;
  const current = observed;
  const limits = reviewed;
  if (!connection || !trader || !current) throw new Error('Inspect the local trader first.');
  if (tag === 0 && (!venue || !limits || !risk)) throw new Error('Review the mandate with a working risk view first.');
  if (tag === 2 && !current.policy) throw new Error('No mandate to revoke.');
  const wallet = (window as typeof window & { solana?: Wallet }).solana;
  if (!wallet) throw new Error('Install a Solana wallet and use a dedicated local owner account.');
  const before = await readMandate(connection, trader);
  if (context !== connectionRevision) return;
  if (!before.owner.equals(current.owner) || !before.delegate.equals(current.delegate) || before.policy?.revision !== current.policy?.revision) {
    observed = before; risk = null; clearReview(); render(); throw new Error('Owner, delegate or revision changed. Review fresh terms.');
  }
  const { publicKey } = await wallet.connect();
  if (!new PublicKey(publicKey.toString()).equals(current.owner)) throw new Error('The selected wallet is not the Phoenix trader owner.');
  const revision = current.policy?.revision ?? 0n;
  const action = tag === 0 ? mandateInstruction(current.owner, venue!, tag, revision, limits!) : disarmInstruction(current.owner, trader, revision, current.policy!.previousDelegate);
  const plan = await buildTransaction(connection, current.owner, action, before.slot);
  if (plan.simulation.value.err) throw new Error(`Not submitted: ${errorLabel(plan.simulation.value.err)}`);
  if (context !== connectionRevision || (tag === 0 && reviewed !== limits)) throw new Error('Review cleared. No transaction submitted.');
  const signed = await wallet.signTransaction(plan.transaction);
  if (context !== connectionRevision || (tag === 0 && reviewed !== limits)) throw new Error('Review cleared. No transaction submitted.');
  const signature = await connection.sendRawTransaction(signed.serialize(), { maxRetries: 3, preflightCommitment: 'confirmed', minContextSlot: plan.simulation.context.slot });
  notice.textContent = `Submitted, not yet confirmed: ${signature}`;
  const confirmed = await connection.confirmTransaction({ signature, ...plan.block }, 'confirmed');
  if (confirmed.value.err) throw new Error(`Rejected on chain: ${errorLabel(confirmed.value.err)}`);
  const after = await readMandate(connection, trader);
  if (context !== connectionRevision) return;
  observed = after;
  clearReview();
  render();
  notice.textContent = tag === 0 && !observed.delegated ? 'Policy exists, but native delegation is not confirmed.' : `${tag === 0 ? 'Arm' : 'Revoke'} confirmed on local RPC: ${signature}`;
}

element('cancel').addEventListener('click', clearReview);
signArm.addEventListener('click', () => void act(() => ownerWrite(0)));
revoke.addEventListener('click', () => void act(() => ownerWrite(2)));

window.setInterval(async () => {
  const { connection, trader, venue } = rpc;
  const revision = connectionRevision;
  if (!observed || !connection || !trader || busy || reading || document.hidden) return;
  reading = true;
  try {
    const next = await readMandate(connection, trader);
    if (revision !== connectionRevision || busy) return;
    if (next.policy?.revision !== observed?.policy?.revision || !observed?.delegate.equals(next.delegate)) {
      risk = null;
      clearReview();
    }
    observed = next;
    render();
    if (venue) await refreshRisk(connection, venue, next);
  } catch {
    if (revision === connectionRevision && !busy) {
      risk = null;
      clearReview();
      render();
      element('status').textContent = 'Watcher stale / offline';
    }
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
