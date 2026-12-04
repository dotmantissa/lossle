# Integrate the Lossle devnet sandbox

**Program ID:** `5CGk4mJrKXwdngy4kMrvK1eijGdy2wLJC7zPfw4xefZj` on **Solana devnet**. This is a separate, synthetic venue backed by the same Lossle mandate state machine as the Phoenix prototype. No Phoenix trades, custody, price feeds, or real positions are involved. It is not a mainnet address or an API for protecting a live trading account.

The deployment is immutable; finalized RPC reports no upgrade authority. The downloaded ELF matched the locally tested build byte for byte. For a no-wallet preview, inspect the [deployed program](https://explorer.solana.com/address/5CGk4mJrKXwdngy4kMrvK1eijGdy2wLJC7zPfw4xefZj?cluster=devnet), [accepted execution](https://explorer.solana.com/tx/4cvBbiLjewKwLjFJfemJrrykev67jxGK7hKr2L7MMx9SgUfpA1TGKrkJnRu3qT39h5pgTe4zjGCVFm1KVfwGLn7u?cluster=devnet), and [rollback transaction](https://explorer.solana.com/tx/m5VkzSXPeVdXbwWwSzaeTCPBNJZgTLh6fMTd2XU4ZkNZhhMvs8AjCfjCHhDRxTSU9ajSH6pM5x2MNgAqC66BTGu?cluster=devnet). The [reproducible receipt](evidence/devnet.json) includes every signature and the unchanged fixture hash for the failed execution.

## Run the third-party flow

Clone this repo, run `npm ci`, and bring two disposable, separately funded **devnet** wallets. The owner pays rent for two small fixture accounts; the keeper pays its own transaction fees, including the fees for deliberate refusals. Never use the deterministic keys from the local Phoenix fixture on a public cluster. You do not deploy a program or run a local validator:

```sh
npx tsx scripts/smoke-sandbox.ts /path/to/devnet-owner.json /path/to/devnet-keeper.json
```

The runner verifies the devnet genesis hash and executable program before signing. It initializes two owner-scoped fixture PDAs; arms both rules; proves the owner cannot execute as keeper and the keeper cannot disarm; demonstrates a kept fill and a failed postcondition with unchanged fixture bytes; disarms both. It prints finalized transaction signatures and both fixture addresses. An expected refusal lands as a failed Solana transaction and charges a devnet fee. The sandboxes retain their receipts and do not expose a rent-refund instruction.

## Build your own client

Use [`shared/sandbox.ts`](shared/sandbox.ts) for the RPC, address, instruction and account codecs. Integrate with your own Solana wallet or transaction signer; the client helpers take public keys and do not require private keys. Call the deployed program directly, not a Lossle HTTP service.

```ts
const rpc = await sandboxDevnet();
const setup = sandboxInstruction(owner, owner, nonce, { action: 'initialize' });
// Sign and confirm setup with the owner before arming.
const arm = sandboxInstruction(owner, owner, nonce, { action: 'arm', revision: 0n, limits });
// After owner confirmation, a different signer may submit the execution transaction.
const execute = sandboxInstruction(keeper, owner, nonce, { action: 'execute', revision: 1n });
const state = await readSandbox(rpc, owner, nonce);
```

Use a distinct unsigned `u64` nonce per fixture. The program initializes a modeled 70 SOL-equivalent position with 40 SOL-equivalent depth. The optional owner-only `thin` action changes depth to 30 after arm. The fixed bid is `149500` ticks. Lots have two base decimals and margin/amount fields use six quote decimals. The runner uses a signed 30–60 SOL-equivalent deep band, `minGain=128981125`, and a future slot expiry. These are test parameters, not trading advice or a dynamic risk model.

### Wire ABI v1

The fixture PDA uses `lossle-sandbox-v1`, the owner's 32-byte key, and the nonce as little-endian `u64`. Accounts are `[actor: signer, fixture: writable]`; only `initialize` makes the actor writable and appends System Program. Instructions encode a `u8` discriminant plus a little-endian `u64` nonce or expected revision, followed by the [`Limits` fields](shared/mandate.ts) for `arm` only. Use the expected revision from the fixture state rather than an application counter.

| Discriminant | Action | Signer | Payload |
| --- | --- | --- | --- |
| `0` | Initialize | Owner | Nonce |
| `1` | Arm | Owner | Revision, `Limits` |
| `2` | Execute | Any separately signing non-owner | Revision |
| `3` | Disarm | Owner | Revision |
| `4` | Thin | Owner | Revision |

The 403-byte fixture layout is `LOSSLAB1`, owner, nonce, depth, position lots, trade sequence, Borsh option flag and space for the 330-byte Lossle policy. Arm starts at revision `0` and stores `1`; disarm advances it to `2` so old signed attempts cannot execute. Failed `execute` returns `6014` when cushion gain falls below the owner's floor. On an accepted execution the program returns the Borsh [`Receipt`](programs/lossle/src/policy.rs) and stores it in the fixture. The synthetic fixture ID is used for the policy's trader and market fields; these are not Phoenix accounts.

## Deployment Boundary

The default native build, browser workbench, and keeper remain local. The checked public devnet and testnet lacked the pinned Phoenix Eternal and Hawkeye programs. The sandbox is the publicly callable integration target; the [native replay](evidence/README.md) separately supplies the real Phoenix/Hawkeye evidence. See the [active-market report](evidence/ACTIVE_MARKET.md) for the open production position-identity and account-scale blockers.

## Owner-approved native execution

On the local native program, a trader can approve a single keeper attempt after the unattended trade window has elapsed. Read the policy with `readMandate(connection, trader)` and the current SOL trade sequence with `readMarketSequence(connection, venue)` from [`shared/observe.ts`](shared/observe.ts). Preview `approvedExecutionInstruction(keeper, owner, venue, policy.revision, tradeSequence)` from [`shared/mandate.ts`](shared/mandate.ts), then have **both** parties sign the exact same transaction with the keeper as fee payer. If the sequence changes before execution, obtain a new quote and signature rather than retrying the old approval.

Opcode `3` encodes the expected revision and approved SOL trade sequence as two little-endian `u64`s. It takes the normal execute accounts and appends the policy owner as a read-only signer. Only the trade-window checkpoint is refreshed for that attempt; the existing exposure checks, limits, expiry, position delegate and cumulative use still apply. A failed settlement rolls back all writes. This path is not part of the immutable synthetic devnet program or the unattended keeper.

Both native execute paths require the SOL and BTC mark slots from the Phoenix asset map to be no more than 32 slots behind the execution clock and not in the future. The program checks them before matching and again before settlement; a failure returns `6018`. Arm and revoke do not require this freshness check. The synthetic devnet sandbox is unchanged.

Alternatively, sign and download the versioned approval file in the local workbench and give it to the separate keeper. The keeper verifies the exact message and owner signature, checks the current sequence, simulates, checks its fee allowance, signs and sends one transaction, and waits for confirmation:

```sh
npm run keeper -- <fixture-dir>/keeper.json --submit-approved lossle-approval.json
```
