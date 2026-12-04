use borsh::{BorshDeserialize, BorshSerialize};

pub type Key = [u8; 32];
pub const POLICY_TAG: [u8; 8] = *b"LOSSLE01";
pub const POLICY_SEED: &[u8] = b"lossle-policy-v1";
pub const MAINTENANCE_BPS: u16 = 10_000;
pub const MATCH_LIMIT: u64 = 16;
pub const POLICY_SIZE: usize = 330;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Rejection {
    Revision = 6000,
    Authority,
    Inactive,
    Expired,
    InvalidLimits,
    Unsupported,
    Delegate,
    PositionChanged,
    Liquidation,
    AboveTrigger,
    StageSpent,
    TooSmall,
    InvalidFill,
    Ratio,
    Cushion,
    Loss,
    Arithmetic,
    Venue,
    StaleMark,
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub expiry_slot: u64,
    pub deep_bps: u16,
    pub trigger_bps: u16,
    pub shallow_lots: u64,
    pub total_lots: u64,
    pub shallow_loss: u64,
    pub total_loss: u64,
    pub floor_ticks: u64,
    pub min_lots: u64,
    pub min_gain: u64,
}

impl Limits {
    pub fn validate(self, slot: u64, selected_lots: u64) -> Result<(), Rejection> {
        let remaining = self.total_lots.checked_sub(self.shallow_lots);
        if self.expiry_slot <= slot
            || self.deep_bps <= MAINTENANCE_BPS
            || self.trigger_bps <= self.deep_bps
            || self.min_lots == 0
            || self.min_lots > self.shallow_lots
            || remaining.is_none_or(|lots| lots < self.min_lots)
            || self.shallow_loss > self.total_loss
            || self.floor_ticks == 0
            || self.min_gain == 0
        {
            return Err(Rejection::InvalidLimits);
        }
        if selected_lots <= self.min_lots {
            return Err(Rejection::TooSmall);
        }
        Ok(())
    }
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Witness {
    pub trader_sequence: u64,
    pub selected_generation: u8,
    pub other_generation: u8,
    pub selected_lots: u64,
    pub other_lots: u64,
    pub sol_trade_sequence: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exposure {
    pub owner: Key,
    pub delegate: Key,
    pub witness: Witness,
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Margin {
    pub equity: i64,
    pub maintenance: u64,
    pub native_liquidatable: bool,
}

impl Margin {
    fn compared(self, threshold: u16) -> Result<bool, Rejection> {
        Ok(product(self.equity, MAINTENANCE_BPS)? < product(self.maintenance, threshold)?)
    }

    fn cushion(self) -> Result<i128, Rejection> {
        if self.native_liquidatable || self.maintenance == 0 {
            return Err(Rejection::Liquidation);
        }
        let cushion = i128::from(self.equity)
            .checked_sub(i128::from(self.maintenance))
            .ok_or(Rejection::Arithmetic)?;
        if cushion <= 0 {
            return Err(Rejection::Liquidation);
        }
        Ok(cushion)
    }
}

fn product(lhs: impl Into<i128>, rhs: impl Into<i128>) -> Result<i128, Rejection> {
    lhs.into()
        .checked_mul(rhs.into())
        .ok_or(Rejection::Arithmetic)
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Stage {
    #[default]
    Shallow,
    Deep,
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Armed,
    Reserved,
    Consumed,
    Revoked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Order {
    pub stage: Stage,
    pub floor_ticks: u64,
    pub min_lots: u64,
    pub cap_lots: u64,
    pub cap_loss: u64,
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Receipt {
    pub slot: u64,
    pub stage: Stage,
    pub before: Margin,
    pub after: Margin,
    pub filled_lots: u64,
    pub charged_loss: u64,
    pub cushion_gain: u64,
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub struct Policy {
    pub tag: [u8; 8],
    pub revision: u64,
    pub owner: Key,
    pub trader: Key,
    pub market: Key,
    pub previous_delegate: Key,
    pub witness: Witness,
    pub limits: Limits,
    pub status: Status,
    pub used_lots: u64,
    pub used_loss: u64,
    pub last_fill: Receipt,
}

impl Policy {
    pub fn arm(
        previous: Option<Self>,
        expected_revision: u64,
        trader: Key,
        market: Key,
        exposure: Exposure,
        limits: Limits,
        slot: u64,
    ) -> Result<Self, Rejection> {
        let revision = previous.map_or(0, |policy| policy.revision);
        if revision != expected_revision {
            return Err(Rejection::Revision);
        }
        if let Some(previous) = previous {
            if previous.owner != exposure.owner || previous.trader != trader {
                return Err(Rejection::Authority);
            }
            if previous.status != Status::Revoked {
                return Err(Rejection::Inactive);
            }
        }
        if exposure.witness.other_lots == 0 {
            return Err(Rejection::Unsupported);
        }
        limits.validate(slot, exposure.witness.selected_lots)?;
        Ok(Self {
            tag: POLICY_TAG,
            revision: next_revision(revision)?,
            owner: exposure.owner,
            trader,
            market,
            previous_delegate: exposure.delegate,
            witness: exposure.witness,
            limits,
            status: Status::Armed,
            used_lots: 0,
            used_loss: 0,
            last_fill: Receipt::default(),
        })
    }

    pub fn revoke(&mut self, owner: Key, expected_revision: u64) -> Result<(), Rejection> {
        if self.owner != owner {
            return Err(Rejection::Authority);
        }
        self.check_revision(expected_revision)?;
        if self.status != Status::Revoked {
            self.revision = next_revision(self.revision)?;
            self.status = Status::Revoked;
        }
        Ok(())
    }

    pub fn check_revision(&self, expected_revision: u64) -> Result<(), Rejection> {
        if self.revision != expected_revision {
            return Err(Rejection::Revision);
        }
        Ok(())
    }

    pub fn verify_execution(
        &self,
        revision: u64,
        slot: u64,
        caller: Key,
        delegate: Key,
        exposure: Exposure,
    ) -> Result<(), Rejection> {
        self.check_revision(revision)?;
        if caller == self.owner || caller == delegate {
            return Err(Rejection::Authority);
        }
        if self.status == Status::Revoked || self.status == Status::Consumed {
            return Err(Rejection::Inactive);
        }
        if slot >= self.limits.expiry_slot {
            return Err(Rejection::Expired);
        }
        if exposure.owner != self.owner || exposure.delegate != delegate {
            return Err(Rejection::Delegate);
        }
        let native_trades = exposure
            .witness
            .sol_trade_sequence
            .checked_sub(self.witness.sol_trade_sequence);
        let pinned = Witness {
            sol_trade_sequence: self.witness.sol_trade_sequence,
            ..exposure.witness
        };
        if pinned != self.witness || native_trades.is_none_or(|count| count > 1) {
            return Err(Rejection::PositionChanged);
        }
        Ok(())
    }

    pub fn order(&self, margin: Margin) -> Result<Order, Rejection> {
        margin.cushion()?;
        if !margin.compared(self.limits.trigger_bps)? {
            return Err(Rejection::AboveTrigger);
        }
        let (stage, cap_lots, cap_loss) = if margin.compared(self.limits.deep_bps)? {
            (
                Stage::Deep,
                remaining(self.limits.total_lots, self.used_lots)?,
                remaining(self.limits.total_loss, self.used_loss)?,
            )
        } else {
            if self.status != Status::Armed {
                return Err(Rejection::StageSpent);
            }
            (
                Stage::Shallow,
                self.limits.shallow_lots,
                self.limits.shallow_loss,
            )
        };
        let position_cap = self.witness.selected_lots.saturating_sub(1);
        let position_cap = match stage {
            Stage::Shallow => position_cap.saturating_sub(self.limits.min_lots),
            Stage::Deep => position_cap,
        };
        let cap_lots = cap_lots.min(position_cap);
        if cap_lots < self.limits.min_lots {
            return Err(Rejection::TooSmall);
        }
        Ok(Order {
            stage,
            floor_ticks: self.limits.floor_ticks,
            min_lots: self.limits.min_lots,
            cap_lots,
            cap_loss,
        })
    }

    pub fn settle(
        &mut self,
        slot: u64,
        before: Margin,
        after: Margin,
        witness: Witness,
    ) -> Result<Receipt, Rejection> {
        let order = self.order(before)?;
        let filled = self
            .witness
            .selected_lots
            .checked_sub(witness.selected_lots);
        let filled_lots = filled
            .filter(|lots| (order.min_lots..=order.cap_lots).contains(lots))
            .ok_or(Rejection::InvalidFill)?;
        if witness.selected_lots == 0
            || witness.other_lots != self.witness.other_lots
            || witness.selected_generation != self.witness.selected_generation
            || witness.other_generation != self.witness.other_generation
        {
            return Err(Rejection::PositionChanged);
        }
        let gain = after
            .cushion()?
            .checked_sub(before.cushion()?)
            .ok_or(Rejection::Arithmetic)?;
        if product(after.equity, before.maintenance)? <= product(before.equity, after.maintenance)?
        {
            return Err(Rejection::Ratio);
        }
        if gain < i128::from(self.limits.min_gain) {
            return Err(Rejection::Cushion);
        }
        let decline = i128::from(before.equity)
            .checked_sub(i128::from(after.equity))
            .ok_or(Rejection::Arithmetic)?;
        let charged_loss = u64::try_from(decline.max(0)).map_err(|_| Rejection::Arithmetic)?;
        if charged_loss > order.cap_loss {
            return Err(Rejection::Loss);
        }
        let used_lots = debit(self.used_lots, filled_lots, self.limits.total_lots)?;
        let used_loss = debit(self.used_loss, charged_loss, self.limits.total_loss)?;
        let receipt = Receipt {
            slot,
            stage: order.stage,
            before,
            after,
            filled_lots,
            charged_loss,
            cushion_gain: u64::try_from(gain).map_err(|_| Rejection::Arithmetic)?,
        };
        self.status = match order.stage {
            Stage::Shallow => Status::Reserved,
            Stage::Deep => Status::Consumed,
        };
        self.used_lots = used_lots;
        self.used_loss = used_loss;
        self.witness = witness;
        self.last_fill = receipt;
        Ok(receipt)
    }
}

fn remaining(cap: u64, used: u64) -> Result<u64, Rejection> {
    cap.checked_sub(used).ok_or(Rejection::Arithmetic)
}

fn debit(used: u64, charged: u64, cap: u64) -> Result<u64, Rejection> {
    used.checked_add(charged)
        .filter(|total| *total <= cap)
        .ok_or(Rejection::Arithmetic)
}

fn next_revision(revision: u64) -> Result<u64, Rejection> {
    revision.checked_add(1).ok_or(Rejection::Arithmetic)
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub enum Instruction {
    Arm {
        expected_revision: u64,
        limits: Limits,
    },
    Execute {
        expected_revision: u64,
    },
    Disarm {
        expected_revision: u64,
    },
    ExecuteApproved {
        expected_revision: u64,
        approved_trade_sequence: u64,
    },
}
