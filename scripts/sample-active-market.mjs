import { createHash } from 'node:crypto';

const api = 'https://perp-api.phoenix.trade';
const rpc = 'https://api.mainnet-beta.solana.com';
const phoenix = 'EtrnLzgbS7nMMy5fbD42kXiUzGg8XQzJ972Xtk1cjWih';
const headerLength = 112;
const marketSymbolOffset = 40;
const tradeSequenceOffset = 80;
const lastTradeSlotOffset = 88;
const superblockOffset = 48;

async function json(url, options) {
  const response = await fetch(url, { ...options, signal: AbortSignal.timeout(15_000) });
  if (!response.ok) throw new Error(`${url} returned HTTP ${response.status}`);
  return response.json();
}

function accountHeader(account, name) {
  if (account?.owner !== phoenix || account?.data?.[1] !== 'base64') {
    throw new Error('Expected a Phoenix account with base64 data');
  }
  const header = Buffer.from(account.data[0], 'base64');
  if (header.length !== headerLength) throw new Error('Unexpected account header length');
  const tag = createHash('sha256').update(`account:${name}`).digest().subarray(0, 8);
  if (!header.subarray(0, 8).equals(tag)) throw new Error(`Wrong Phoenix account type: ${name}`);
  return header;
}

const [market, keys] = await Promise.all([
  json(`${api}/v1/view/exchange/market/SOL`),
  json(`${api}/v1/view/exchange/keys`),
]);
const orderbook = market.marketPubkey;
const activeTraderBuffer = keys.activeTraderBuffer?.[0];
if (!orderbook || !activeTraderBuffer) throw new Error('Phoenix metadata lacks account addresses');

const { error, result } = await json(rpc, {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify({
    jsonrpc: '2.0',
    id: 1,
    method: 'getMultipleAccounts',
    params: [[orderbook, activeTraderBuffer], {
      commitment: 'finalized',
      encoding: 'base64',
      dataSlice: { offset: 0, length: headerLength },
    }],
  }),
});
if (error) throw new Error(error.message);
const book = accountHeader(result.value[0], 'orderbook');
const buffer = accountHeader(result.value[1], 'active_trader_buffer');
const symbol = book.toString('ascii', marketSymbolOffset, marketSymbolOffset + 16).replace(/\0+$/, '');
if (symbol !== 'SOL') throw new Error(`Not the SOL book: ${symbol}`);

console.log(JSON.stringify({
  sampledAt: new Date().toISOString(),
  slot: result.context.slot,
  orderbook,
  tradeSequence: book.readBigUInt64LE(tradeSequenceOffset).toString(),
  lastTradeSlot: book.readBigUInt64LE(lastTradeSlotOffset).toString(),
  activeTraderBuffer,
  activeEntries: buffer.readUInt32LE(superblockOffset),
  bufferArenas: buffer.readUInt16LE(superblockOffset + 4),
}));
