# Main-track submission brief

**Lossle — keep the partial fill only if it buys enough margin cushion.** A cross-margin Phoenix trader signs a price-bounded, reduce-only trim and a minimum improvement in account health without handing over their trading key. Lossle matches through Phoenix, reads the resulting margin through Hawkeye, and rolls back the match in the same Solana transaction if the trader's terms aren't met.

## Judge walkthrough

1. [Watch the short local walkthrough](workbench.webm) for owner arm, independent keeper execution, and owner revoke.
2. [Inspect or rerun the native evidence](README.md). On the clean book, both Lossle and the native IOC fill 40 SOL and gain $147.407 in cushion. On the thinner book, the ordinary IOC keeps 30 SOL with $110.55525 improvement, below the signed $128.981125 floor. Lossle reaches real Phoenix matching, then rolls back when Hawkeye's actual result misses the owner's floor. Relevant account hashes remain unchanged.
3. [See the active-market recovery case](ACTIVE_MARKET.md#native-local-replay). After eight unrelated fills, a fresh owner co-signature lets Lossle keep the same qualifying 39.84 SOL partial as the native control, without changing the original limits. The unattended mode still refuses after two unrelated fills; public Phoenix trading is not enabled.
4. [Integrate the immutable public devnet sandbox](../INTEGRATION.md) or inspect its [finalized receipts](devnet.json). No program deployment or website is needed. The sandbox uses a synthetic venue; the real Phoenix execution evidence is local. No human adoption or public Phoenix performance is claimed.

## Published Main-Track Criteria

| Criterion | What this entry demonstrates | Remaining gap |
| --- | --- | --- |
| Real user and problem | The target is a Phoenix cross-margin trader delegating a tightly bounded partial exit, not an operator with unrestricted trading authority. | No consenting human trader pilot or validated demand; the independent AI tester declined unattended use of the current rule. |
| Working end-to-end demo | Local owner/keeper/revoke on a validator, real Phoenix/Hawkeye execution and rollback in LiteSVM, and a separate public devnet integration flow with synthetic depth. | No live Phoenix deployment or public trading receipt. |
| Why Solana | The real venue match, risk observation, and policy decision execute in one atomic Solana transaction, so the keeper cannot keep a match that fails the user's postcondition. The mandate is shared state callable by separate signers. | Production support and scale are not established. |
| Execution quality | Public source, pinned versions, reproducible evidence, owner/keeper separation, explicit fail-closed scope and a third-party ABI. | Hackathon prototype, not audited production infrastructure. |

## Entry Checklist

- [x] Use the main perpetuals track. Do not claim the prediction-market pm-AMM bounty or published user/volume metrics.
- [x] Supply a public repo, recorded demo, and reproducibility instructions. The [organizer's entry rules](https://hackathons.solana.com/hackathons/perps-and-prediction-markets) require at least one GitHub, live demo, or video link, and distinguish new work from existing components.
- [x] Attribute existing tech: Ellipsis Labs' Phoenix Eternal matching, Hawkeye margin views, and pinned Rise SDK and fixture. The hackathon work is the Lossle policy/guard and CPI composition, keeper, workbench, replay, and public sandbox integration.
- [ ] The team must register and submit one project through the organizer by **December 8, 2026, 4:00 p.m. ET** (**10:00 p.m. WAT**). This brief is not a submission receipt.
