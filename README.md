# Lossle

Lossle lets a Phoenix cross-margin trader authorize a bounded SOL trim without handing a keeper a trading key. It sends a price-limited, reduce-only IOC and commits only if the actual fill improves both the maintenance ratio and the dollar cushion within the signed limits. It is not insurance, financial advice, or a guarantee of execution or liquidation avoidance.

**Status: real-program local prototype.** In the pinned LiteSVM replay, both Lossle and a native IOC baseline fill **40 SOL** on the same clean book. The cushion rises **$147.407**. After the same maker-depth change, the baseline fills **30 SOL** and adds **$110.55525**, below the signed **$128.981125** minimum. Lossle reaches matching and rolls the IOC back; hashes for the rule, trader, maker, book, index and active buffer are unchanged. A separate keeper succeeds, native delegate rotation stops execution, and the owner can revoke. See the [native receipt](evidence/native.json) and [recorded local walkthrough](evidence/workbench.webm).

**Public integration:** The [Solana devnet sandbox](INTEGRATION.md) is live at `5CGk4mJrKXwdngy4kMrvK1eijGdy2wLJC7zPfw4xefZj`. Anyone can integrate with their own devnet wallets without deploying a program. It runs the same mandate policy against a synthetic venue, not against Phoenix. See [finalized devnet receipts](evidence/devnet.json) and the [hackathon submission brief](evidence/SUBMISSION.md).

## Reproduce

Prerequisites: host Rust 1.95+, Git, a C toolchain, Node 22.12+ and Agave `cargo-build-sbf` / `solana-test-validator`. Use a dedicated local machine or test account. See [`evidence/README.md`](evidence/README.md) for the pinned toolchain, ELF hashes, native tests, and the upstream wrapper failure.

```sh
cargo test --locked -p lossle
npm ci
npm test
npm run build
bash scripts/local-workbench.sh prepare
```

`prepare` builds the program, obtains the public Phoenix and Hawkeye ELFs with read-only RPC requests, runs the real LiteSVM experiment, and prints the local snapshot directory. Run `bash scripts/local-workbench.sh serve <fixture-dir>` in one terminal, then `npm run dev` in another. The workbench reads the seeded local account at `http://127.0.0.1:8899`; the evidence viewer also works without a validator. Do not reuse, fund, or import the deterministic fixture keys into a wallet that holds public-cluster funds. For interactive signing use a disposable wallet profile with only the generated `owner-keypair.json`; the fixture directory is Git-ignored.

The recorded walkthrough is an automated browser run with the local fixture key, not a wallet-extension or trader trial. To reproduce it, install Playwright and Chromium, start a fresh validator and `npm run dev -- --port 5179`, then run `LOSSLE_CAPTURE=walkthrough.webm node scripts/smoke-browser.mjs <fixture-dir>`. The smoke run only signs Lossle arm/revoke with the deterministic local owner, and runs the CLI using the separate payer. On hosts that default to a cross-compiler, run `CC=gcc CXX=g++ bash scripts/local-workbench.sh prepare`.

The exact native replay terms are 3,000 minimum/shallow lots, 6,000 total lots, 10,000,000 shallow / 20,000,000 total loss quote lots, 149,500 floor ticks, and 128,981,125 minimum gain quote lots. The editable UI example is separate. Review what you sign. The CLI uses only the separate generated payer:

```sh
npm run keeper -- <fixture-dir>/keeper.json --once
npm run keeper -- <fixture-dir>/keeper.json --send-local
```

The keeper simulates by default. It refuses non-loopback RPC, stale marks, an unsupported payer, or failed simulation, and caps fees at 100,000 lamports per run. A landed failure can still charge the keeper. The validator snapshot does not continuously update its oracle; after 32 slots the keeper intentionally refuses it. Restart from a fresh fixture for a timed local workflow. The LiteSVM proof is deterministic and independent of this window.

For a trade that has outlived the unattended window, Lossle also supports a [fresh two-signature approval](INTEGRATION.md#owner-approved-native-execution). It does not rearm the mandate, reset its limits, or enable unattended trading on mainnet.

## Scope and trust

- One fixture-shaped Phoenix cross account: long SOL and BTC, quote collateral, no conditional/legacy stops, resting orders, splines or additional exposure, and one arena per Phoenix index/buffer. The on-chain accounts and Hawkeye return data are checked; clients cannot supply order payloads.
- The owner can revoke and restore the prior position authority in one transaction, or stop Lossle immediately using native Phoenix position-authority rotation. The PDA can only sign the derived IOC, not a withdrawal or arbitrary order.
- Phoenix’s native position generation distinguished a same-size, same-entry-basis reopen in the local replay; the trader-header sequence did not. The current guard still allows **at most one intervening SOL trade event**. Live activity exceeds that window, and the sampled active buffer is larger than this build supports. See [active-market verification](evidence/ACTIVE_MARKET.md) for the rollout blockers and AI trader stress test.
- Positive observed declines in effective collateral consume the allowance; gains do not replenish it. A deep partial consumes the rule even if health remains below the trigger. Price gaps, weak depth, limits, stale observations or absent keepers can all result in no fill.
- The real Phoenix integration, browser workbench and keeper are local. The separate public sandbox has no real trading or custody. No independently observed human trader trial, mainnet deployment, or hackathon submission is claimed.

## Credits

Ellipsis Labs’ Phoenix Eternal matches trades, Hawkeye computes risk, and the pinned Rise SDK provides the account decoders, CPI and native fixture. Lossle adds the signed mandate, position guard, outcome rollback, independent keeper, and [review workbench](docs/workbench.md).
