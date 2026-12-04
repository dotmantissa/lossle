import { Buffer } from 'buffer';
import { Connection, PublicKey, TransactionInstruction } from '@solana/web3.js';
import { buildHawkeyeViewBboIx, buildHawkeyeViewMarginIx, decodeHawkeyeReturnData, decodeOrderbookHeader, decodeTrader } from '@ellipsis-labs/rise';
import { buildTransaction, CONFIG, decodePolicy, derivePolicy, errorLabel, HAWKEYE, LOSSLE, PHOENIX, type Venue } from './mandate';

type View = ReturnType<typeof buildHawkeyeViewMarginIx>;
function nativeView(view: View) {
  return new TransactionInstruction({
    programId: new PublicKey(view.programAddress), data: Buffer.from(view.data),
    keys: view.accounts.map((account) => ({ pubkey: new PublicKey(account.address), isSigner: account.role >= 2, isWritable: account.role % 2 === 1 })),
  });
}

export async function readMandate(connection: Connection, traderKey: PublicKey) {
  const address = derivePolicy(traderKey);
  const { context, value: [rule, trader] } = await connection.getMultipleAccountsInfoAndContext([address, traderKey], 'confirmed');
  if (!trader?.owner.equals(PHOENIX)) throw new Error('Canonical Phoenix trader unavailable');
  if (rule?.data.length && !rule.owner.equals(LOSSLE)) throw new Error('Policy address has the wrong owner');
  const policy = rule?.owner.equals(LOSSLE) ? decodePolicy(rule.data) : null;
  if (policy && !policy.trader.equals(traderKey)) throw new Error('Policy does not match configured trader');
  const native = decodeTrader(trader.data);
  const owner = new PublicKey(native.authority);
  const delegate = new PublicKey(native.positionAuthority);
  return { address, trader: traderKey, policy, owner, delegate, delegated: delegate.equals(address), slot: context.slot };
}

export async function readMarketSequence(connection: Connection, venue: Venue, minContextSlot?: number) {
  const { context, value } = await connection.getAccountInfoAndContext(venue.book, { commitment: 'confirmed', minContextSlot });
  if (!value?.owner.equals(PHOENIX)) throw new Error('Canonical Phoenix book unavailable');
  const { tradeSequenceNumber } = decodeOrderbookHeader(value.data);
  return { tradeSequence: tradeSequenceNumber.sequenceNumber, slot: context.slot };
}

export async function readRisk(connection: Connection, venue: Venue, current: Awaited<ReturnType<typeof readMandate>>, feePayer?: PublicKey) {
  if (!current.trader.equals(venue.trader) || (current.policy && !current.policy.market.equals(venue.book))) throw new Error('Policy venue does not match configured trader and market');
  const base = { phoenixProgramAddress: PHOENIX.toBase58(), globalConfigurationAddress: CONFIG.toBase58(), globalTraderIndex: [venue.index.toBase58()], activeTraderBuffer: [venue.active.toBase58()], perpAssetMap: venue.assets.toBase58() };
  const marginIx = buildHawkeyeViewMarginIx({ ...base, traderAccount: venue.trader.toBase58() } as Parameters<typeof buildHawkeyeViewMarginIx>[0]);
  const bboIx = buildHawkeyeViewBboIx({ ...base, orderbook: venue.book.toBase58(), splineCollection: venue.spline.toBase58() } as Parameters<typeof buildHawkeyeViewBboIx>[0]);
  const read = async (instruction: View) => {
    const { simulation } = await buildTransaction(connection, feePayer ?? current.owner, nativeView(instruction), current.slot);
    if (simulation.value.err) throw new Error(`Hawkeye: ${errorLabel(simulation.value.err)}`);
    const payload = simulation.value.returnData;
    if (!payload || payload.programId !== HAWKEYE.toBase58() || payload.data[1] !== 'base64') throw new Error('Unverified Hawkeye return data');
    return { slot: simulation.context.slot, decoded: decodeHawkeyeReturnData(Buffer.from(payload.data[0], 'base64')) };
  };
  const [health, quote, market] = await Promise.all([read(marginIx), read(bboIx), readMarketSequence(connection, venue, current.slot)]);
  if (health.decoded.kind !== 'view_margin' || quote.decoded.kind !== 'view_bbo') throw new Error('Unexpected Hawkeye response type');
  return {
    healthSlot: health.slot, quoteSlot: quote.slot, marketSlot: market.slot, tradeSequence: market.tradeSequence, markSlot: quote.decoded.markPriceLastUpdatedSlot,
    bid: quote.decoded.bestBidTicks, positions: health.decoded.positionCount,
    margin: { equity: health.decoded.effectiveCollateralQuoteLots, maintenance: health.decoded.maintenanceMarginQuoteLots, liquidatable: health.decoded.isLiquidatable },
  };
}

export async function observe(connection: Connection, venue: Venue, feePayer?: PublicKey) {
  const current = await readMandate(connection, venue.trader);
  return { ...current, ...await readRisk(connection, venue, current, feePayer) };
}
