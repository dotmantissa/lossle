use lossle::policy::*;

const OWNER: Key = [1; 32];
const DELEGATE: Key = [2; 32];
const CALLER: Key = [3; 32];
const TRADER: Key = [4; 32];
const MARKET: Key = [5; 32];

const LIMITS: Limits = Limits {
    expiry_slot: 100,
    deep_bps: 11_500,
    trigger_bps: 13_000,
    shallow_lots: 125,
    total_lots: 250,
    shallow_loss: 250,
    total_loss: 500,
    floor_ticks: 6540,
    min_lots: 100,
    min_gain: 1000,
};

fn witness(lots: u64, sequence: u64) -> Witness {
    Witness {
        trader_sequence: sequence,
        selected_generation: 1,
        other_generation: 1,
        selected_lots: lots,
        other_lots: 200,
        sol_trade_sequence: 3,
    }
}

fn exposure(lots: u64, sequence: u64) -> Exposure {
    Exposure {
        owner: OWNER,
        delegate: DELEGATE,
        witness: witness(lots, sequence),
    }
}

fn arm() -> Policy {
    Policy::arm(None, 0, TRADER, MARKET, exposure(500, 1), LIMITS, 1).unwrap()
}

fn margin(equity: i64, maintenance: u64) -> Margin {
    Margin {
        equity,
        maintenance,
        native_liquidatable: false,
    }
}

#[test]
fn exact_bands_and_liquidation_flag() {
    let rule = arm();
    for (equity, expected) in [
        (10_000, Err(Rejection::Liquidation)),
        (10_001, Ok(Stage::Deep)),
        (11_499, Ok(Stage::Deep)),
        (11_500, Ok(Stage::Shallow)),
        (12_999, Ok(Stage::Shallow)),
        (13_000, Err(Rejection::AboveTrigger)),
    ] {
        assert_eq!(
            rule.order(margin(equity, 10_000)).map(|order| order.stage),
            expected
        );
    }
    let liquidatable = Margin {
        native_liquidatable: true,
        ..margin(11_499, 10_000)
    };
    assert_eq!(rule.order(liquidatable), Err(Rejection::Liquidation));
    assert_eq!(rule.order(margin(10, 0)), Err(Rejection::Liquidation));
}

#[test]
fn partial_success_reserves_only_remaining_budget() {
    let mut rule = arm();
    assert_eq!(rule.order(margin(11000, 10000)).unwrap().cap_lots, 250);
    let receipt = rule
        .settle(
            3,
            margin(12000, 10000),
            margin(11800, 8600),
            witness(400, 2),
        )
        .unwrap();
    assert_eq!(
        (
            receipt.filled_lots,
            receipt.charged_loss,
            receipt.cushion_gain
        ),
        (100, 200, 1200)
    );
    assert_eq!(rule.status, Status::Reserved);
    assert_eq!(rule.order(margin(12000, 10000)), Err(Rejection::StageSpent));
    let deep = rule.order(margin(11000, 10000)).unwrap();
    assert_eq!((deep.cap_lots, deep.cap_loss), (150, 300));
    rule.settle(
        4,
        margin(11000, 10000),
        margin(11200, 8900),
        witness(290, 3),
    )
    .unwrap();
    assert_eq!(
        (rule.status, rule.used_lots, rule.used_loss),
        (Status::Consumed, 210, 200)
    );
    assert_eq!(
        rule.verify_execution(1, 5, CALLER, DELEGATE, exposure(290, 3)),
        Err(Rejection::Inactive)
    );
}

#[test]
fn shallow_fill_preserves_enough_position_for_a_deep_minimum() {
    let shallow = margin(12_000, 10_000);
    let deep = margin(11_000, 10_000);
    let mut rule = Policy::arm(None, 0, TRADER, MARKET, exposure(225, 1), LIMITS, 1).unwrap();
    assert_eq!(rule.order(shallow).unwrap().cap_lots, 124);
    assert_eq!(
        rule.settle(2, shallow, margin(11_800, 8_600), witness(100, 2)),
        Err(Rejection::InvalidFill),
    );
    rule.settle(2, shallow, margin(11_800, 8_600), witness(101, 2))
        .unwrap();
    assert_eq!(rule.status, Status::Reserved);
    assert_eq!(rule.order(deep).unwrap().cap_lots, 100);

    let too_small = Policy::arm(None, 0, TRADER, MARKET, exposure(200, 1), LIMITS, 1).unwrap();
    assert_eq!(too_small.order(shallow), Err(Rejection::TooSmall));
    assert_eq!(too_small.order(deep).unwrap().cap_lots, 199);
}

#[test]
fn failed_postcondition_leaves_policy_untouched() {
    let initial = arm();
    let before = margin(11000, 10000);
    for (after, position, expected) in [
        (margin(11200, 9500), witness(400, 2), Rejection::Cushion),
        (margin(10700, 9800), witness(400, 2), Rejection::Ratio),
        (margin(10300, 8000), witness(400, 2), Rejection::Loss),
        (
            margin(10400, 10500),
            witness(400, 2),
            Rejection::Liquidation,
        ),
        (margin(11200, 8900), witness(401, 2), Rejection::InvalidFill),
        (
            margin(11200, 8900),
            Witness {
                other_lots: 201,
                ..witness(400, 2)
            },
            Rejection::PositionChanged,
        ),
    ] {
        let mut rule = initial;
        assert_eq!(rule.settle(4, before, after, position), Err(expected));
        assert_eq!(rule, initial);
    }
}

#[test]
fn revision_expiry_delegation_and_position_witness_are_independent() {
    let mut rule = arm();
    assert_eq!(
        rule.verify_execution(1, 99, CALLER, DELEGATE, exposure(500, 1)),
        Ok(())
    );
    assert_eq!(
        rule.verify_execution(1, 100, CALLER, DELEGATE, exposure(500, 1)),
        Err(Rejection::Expired)
    );
    assert_eq!(
        rule.verify_execution(1, 99, OWNER, DELEGATE, exposure(500, 1)),
        Err(Rejection::Authority)
    );
    let rotated = Exposure {
        delegate: OWNER,
        ..exposure(500, 1)
    };
    assert_eq!(
        rule.verify_execution(1, 99, CALLER, DELEGATE, rotated),
        Err(Rejection::Delegate)
    );
    assert_eq!(
        rule.verify_execution(1, 99, CALLER, DELEGATE, exposure(500, 2)),
        Err(Rejection::PositionChanged)
    );
    assert_eq!(rule.revoke(CALLER, 1), Err(Rejection::Authority));
    rule.revoke(OWNER, 1).unwrap();
    rule.revoke(OWNER, 2).unwrap();
    let rearmed = Policy::arm(Some(rule), 2, TRADER, MARKET, rotated, LIMITS, 2).unwrap();
    assert_eq!(rearmed.revision, 3);
    assert_eq!(
        rearmed.verify_execution(1, 99, CALLER, DELEGATE, exposure(500, 1)),
        Err(Rejection::Revision)
    );
}

#[test]
fn codec_is_strict_and_inactive_records_keep_their_size() {
    let mut rule = arm();
    let encoded = borsh::to_vec(&rule).unwrap();
    assert_eq!(encoded.len(), POLICY_SIZE);
    assert_eq!(&encoded[..8], &POLICY_TAG);
    assert_eq!(borsh::from_slice::<Policy>(&encoded).unwrap(), rule);
    rule.revoke(OWNER, 1).unwrap();
    assert_eq!(borsh::to_vec(&rule).unwrap().len(), encoded.len());
    let mut instruction = borsh::to_vec(&Instruction::Execute {
        expected_revision: 1,
    })
    .unwrap();
    assert_eq!(instruction.len(), 9);
    instruction.push(1);
    assert!(borsh::from_slice::<Instruction>(&instruction).is_err());
}
