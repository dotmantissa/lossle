# Lossle

## Platform

Web workbench and TypeScript command line. The first execution environment is local Solana tooling, with native Phoenix and Hawkeye code in LiteSVM.

## Trader and task

From the implementation brief: a Phoenix cross-margin trader with two supported longs wants one bounded SOL reduction without handing a service a general trading key. The owner inspects the exact authority change and mandate before signing; a separate keeper pays to invoke it. User preference and adoption are not established.

## Non-goals

No advice, custody, auto-rearm, market fallback, liquidation guarantee, or production service claim. A receipt exists only for committed effects; synthetic reserve examples and local LiteSVM results must be labeled distinctly.
