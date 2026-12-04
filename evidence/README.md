# Local verification

The pinned reference and fixture are from [Ellipsis Labs Rise](https://github.com/Ellipsis-Labs/rise-public/tree/84e95e5946aae60d4911ec509d43c1c27d5d3a62). Phoenix matches orders; Hawkeye computes risk. Neither is Lossle code. The SDK fixture creates local fake USDC collateral and contains public test signers. Never fund or reuse those signers on a public cluster.

## Toolchain and artifacts

Use a recent host Rust, a C toolchain, and Agave `cargo-build-sbf`. The first build used Agave `v4.4.2`, `cargo-build-sbf 4.5.0`, platform-tools `v1.57` (Rust `1.95.0`), and host Rust `1.99.0`.

```sh
cargo build-sbf --manifest-path programs/lossle/Cargo.toml -- --locked
PHOENIX_MAINNET_BPF_PROGRAMS=1 \
PHOENIX_MAINNET_BPF_PROGRAM_CACHE_DIR="$PWD/.lossle-local/elf" \
LOSSLE_EVIDENCE="$PWD/evidence/native.json" \
cargo test --locked -p lossle-litesvm --test native -- --ignored --nocapture
```

The RPC flag only reads program bytes. It does not send a transaction. To reproduce with existing artifacts, omit it and set `RISE_SDK_LOCALNET_ETERNAL_SO`, `RISE_SDK_LOCALNET_EMBER_SO`, and `RISE_SDK_LOCALNET_HAWKEYE_SO` to verified ELF files. The native test fails on missing artifacts. The published network programs can upgrade; compare downloaded hashes before publishing a new receipt.

| Program | SHA-256 of initial local fixture ELF |
| --- | --- |
| Eternal | `de072ffb995179fc20629f9eed1537ae43e02521edc0cba3d4c724d2409f4698` |
| Ember | `cbf33bb02b0f6b30dcc8083e80ee7e3e9565647236b084074fc754aa6753ded0` |
| Hawkeye | `20ce7b3580d8ead7000778c7f1622c9d1e4df0525e68b39bb34ff6822795dd84` |
| Flight | `4346e812ddcd996c2d924a462099f73e27a61e0416ee181343b4621c47f27b08` |
| Lossle | `8d9e667833cac27df5e87f022d66208047fd2ca034aab0229c8c86a0aea48e99` |

The pinned upstream close-and-withdraw wrapper compiled to `6d6527e09aa7065de8481eb556cb0326f7b79fbfdd4aef99186a947dbefd61a3` with a 4,480-byte stack-frame diagnostic. Its integration test opened a native BTC position and authenticated Hawkeye margin and asset reads, then failed on the wrapper's account borrow during the close-and-withdraw flow. This is **not** a passing upstream replay. Lossle uses a separate wrapper and does not call that reference program or withdraw funds.

LiteSVM receipts are not public-cluster receipts. Failed logs are not confirmed trades. The fee payer may still be charged on landed failure; hashes cover writable protocol and policy state, not the fee payer's lamports.

## What is proven

| Check | Evidence |
| --- | --- |
| Native clean tie and adverse match rollback | `native.json`: equal kept fill, distinct adverse native match, failure after native CPI, unchanged hashes. |
| Delegation and position | Separate payer, owner revoke, native rotation, actual same-size SOL close/reopen rejection, and mark-only updates. |
| Tranches and bounds | Native shallow exact-minimum fill preserves the remaining tranche. Rust tests verify the cumulative caps, terminal deep state, expiry and exact health bands. |
| Wire, compute and fees | The tested one-signer execute uses 648 bytes and 123,406 compute units; the landed local rollback still costs the keeper 5,000 lamports. |
| Local RPC workbench | `workbench.webm`: inspected the exported snapshot, signed arm with the fixture owner, simulated and submitted from a separate keeper, confirmed the 40 SOL fill, then confirmed revoke. The rollback display uses the separate LiteSVM receipt. Browser automation is not trader feedback. |
| Fresh owner approval | The native replay matches the native IOC after eight unrelated fills with a fresh co-signature. Refuses a stale sequence, wrong/missing signer, or same-size reopen, and still rolls back when the realized gain falls short. See [active-market evidence](ACTIVE_MARKET.md#native-local-replay). |
| Not demonstrated | Production liveness and account scale, exhaustive venue mutation paths, independent trader trials, or a public deployment. |

See [active-market verification](ACTIVE_MARKET.md) for the native position-generation check, unrelated-fill replay, and read-only mainnet scope check. The separate AI trader proxy is not a human trial.

The [public devnet sandbox receipt](devnet.json) is separate from `native.json`. It proves deployment, direct third-party calls, role enforcement, kept synthetic partial, and runtime rollback with a modeled book. The real Phoenix/Hawkeye replay above is local, not a devnet trading receipt.
