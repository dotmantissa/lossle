# Lossle workbench

The workbench is the local owner interface for a bounded SOL reduction on a supported Phoenix cross-margin account. The owner reviews the native authority change and signed mandate; a separate keeper invokes the rule. The public devnet sandbox is a separate integration test, not a live venue.

The layout follows a pre-trade ticket: tabular quantities, green confirmations, amber trigger bands, and red refusals or revocations. The distinct health bands show the signed thresholds, not a market history.

The first view shows the current status, the maintenance threshold, and the ticket. A separate review step shows the exact native values and delegate before a wallet prompt. The workbench and recorded replay remain distinct. Content order is stable on narrow screens, and text labels accompany color-coded states.

The owner can inspect and revoke an existing mandate using only the local RPC endpoint and trader address. Hawkeye or other market inputs are required for risk inspection and arm, not revoke. Revoke still simulates the owner transaction and waits for confirmation before reporting success.

A shallow trim is capped so at least one deep minimum fill plus one base lot stays open. A position too small for two such partials can still qualify directly in the deep band; availability of a qualifying future fill is not guaranteed.

The health band is not an execution guarantee. Enter the separate keeper’s public key under **Local keeper handoff** to simulate an unattended attempt and see any on-chain refusal. If the market has moved past the unattended window, preview owner approval, sign the reviewed message, and give the downloaded JSON file to the keeper. Obtain a new approval if the market sequence changes or the transaction blockhash expires. Never share wallet keypairs.
