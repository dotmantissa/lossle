# Active-market position check

**Verdict: keep the current guard; do not deploy for public trading.** Native position generations distinguished the tested close/reopen and ignored unrelated fills. They are one-byte values, not a proven non-reusable identity across Phoenix's position mutation paths. The current shared-buffer check also excludes the measured mainnet snapshot. Nothing in the program, account layout, or keeper was relaxed.

## Mainnet observation (read-only)

`node scripts/sample-active-market.mjs` resolves the SOL-PERP and active-buffer accounts from Phoenix's public API and reads their Phoenix-owned headers at the same finalized Solana slot. It needs no key and sends no transactions. The decoder follows the pinned [orderbook header](https://github.com/Ellipsis-Labs/rise-public/blob/84e95e5946aae60d4911ec509d43c1c27d5d3a62/rust/accounts/src/orderbook/header.rs) and [arena prefix](https://github.com/Ellipsis-Labs/rise-public/blob/84e95e5946aae60d4911ec509d43c1c27d5d3a62/rust/accounts/src/multi_arena.rs).

| UTC, Dec 3, 2026 | Finalized slot | SOL trade sequence | Active entries |
| --- | ---: | ---: | ---: |
| 21:05:34 | 477115469 | 2,455,943 | — |
| 21:07:26 | 477115987 | 2,455,947 | — |
| 21:10:57 | 477116972 | 2,455,952 | 869 |
| 21:13:39 | 477117725 | 2,455,959 | 862 |

The current window would be exceeded by these counter changes regardless of which accounts traded. The active buffer was one arena but had **862–869 entries**; Lossle rejects more than **128** before inspecting the trader. Raising the cap alone would not validate cost: the pinned SDK's `iter_entry_ids` scans the shared tree. The book's recent-trade ring has a maker key but no taker key, so it cannot prove that the selected trader did not participate.

## Native local replay

Run the [pinned LiteSVM replay](README.md#toolchain-and-artifacts) with `--nocapture` and look for `witness lifecycle` and `witness active market`. These are real Phoenix/Hawkeye program executions on local balances, not mainnet fills.

| Local action | Observed result |
| --- | --- |
| Owner reduces by 5 SOL | Position generation stays at `1`, and trader-wide position sequence stays at `2`. Lossle rejects on changed size; continuity is not permission to trade against new terms. |
| Owner closes and reopens at the same 70 SOL and virtual quote basis | Trader-header sequence stays at `2`; the selected position generation changes from `1` to `4`. The trader-wide position sequence advances from `2` to `3` when flat and `4` at reopen. The stale mandate refuses. |
| Eight unrelated SOL matches | The protected position, collateral, and native position counters stay unchanged; the current guard first refuses at match two. On the same book after eight matches, the native reduce-only control fills **39.84 SOL** and adds **$146.817372** in cushion, above the signed **$128.981125** minimum. |

These lifecycle cases used a Phoenix **cold** trader, whose canonical positions reside in its trader account. Treat the byte-sized generations as an additional check, not as an authorization to extend the market window. Before public use, obtain or establish an authoritative, non-reusable position generation across hot/cold transitions, side flips, liquidation and privileged mutations, and prove that the supported-exposure checks fit the live account scale and compute budget.

## Independent Agent Trial

An independent AI trader proxy ran 20 paper scenarios against four strategies, including unrelated fills, manual trims, a flat/reopen, and weak depth. It independently reran the native test and confirmed the refusal after the second unrelated fill, the qualifying native control after the eighth, and the stale-mandate rejection on same-size reopen. It would not arm this build unattended and preferred a native owner-controlled IOC. It expected unrelated market traffic not to cancel a still-eligible rule and a full close to require fresh consent. It also wanted routine partial trims to remain eligible; that differs from Lossle's current signed-size policy. This is not a human trader trial or evidence of demand.
