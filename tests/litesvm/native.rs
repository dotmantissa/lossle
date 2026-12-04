use std::{
    collections::BTreeSet,
    env, fs,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::STANDARD};

use lossle::{
    ID,
    policy::{Instruction as Mandate, Limits, POLICY_SEED, Policy, Rejection, Status},
};
use phoenix_rise_accounts::{
    active_trader_buffer::{ActiveTraderBuffer, TraderPositionId},
    global_trader_index::GlobalTraderIndex,
    orderbook::{NodePointer, Orderbook},
    pda::derive_stop_loss_address,
    perp_asset_map::PerpAssetMap,
    trader::Trader,
};
use phoenix_rise_ix::{
    constants::{
        PROD_PHOENIX_GLOBAL_CONFIGURATION, PROD_PHOENIX_LOG_AUTHORITY, PROD_PHOENIX_PROGRAM_ID,
    },
    delegate_trader::{DelegateTraderParams, create_delegate_trader_ix},
    hawkeye::{
        HAWKEYE_PROGRAM_ID, HawkeyeReturnData, HawkeyeTraderViewAccounts, ViewMarginReturn,
        create_hawkeye_view_margin_ix, decode_hawkeye_return_data,
    },
    market_order::{MarketOrderParams, create_place_market_order_ix},
    types::{OrderFlags, SelfTradeBehavior, Side},
};
use phoenix_rise_litesvm_test::sdk_localnet_seed_bytes;
use phoenix_rise_litesvm_test::{
    FixtureActor, FixtureOraclePriceUpdate, SdkLocalnetContext, SdkLocalnetProgram,
    decode_fixture_instruction, default_sdk_localnet_fixture, find_sdk_localnet_program_paths,
    parse_pubkey, parse_pubkeys,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use solana_compute_budget_interface::ComputeBudgetInstruction;
use solana_instruction::{AccountMeta, Instruction, error::InstructionError};
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_transaction::{Message, Transaction};
use solana_transaction_error::TransactionError;

const PROGRAM: Pubkey = Pubkey::new_from_array(ID);
const SYSTEM: Pubkey = Pubkey::new_from_array([0; 32]);
const COMPUTE_CAP: u32 = 1_100_000;
const WIRE_LIMIT: usize = 1232;
const SOL_OPEN: u64 = 7000;
const TRIM_CAP: u64 = 5000;
const MIN_FILL: u64 = 3000;

fn key(value: &str) -> Pubkey {
    parse_pubkey(value).unwrap()
}

fn setup() -> SdkLocalnetContext {
    let path = env::var_os("LOSSLE_SBF")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/deploy/lossle.so")
        });
    assert!(
        path.is_file(),
        "build the Lossle ELF first: {}",
        path.display()
    );
    let paths = find_sdk_localnet_program_paths().expect("supply Phoenix, Ember and Hawkeye ELFs");
    let fixture = default_sdk_localnet_fixture().expect("pinned Phoenix fixture decodes");
    let mut context = SdkLocalnetContext::new_with_programs(
        fixture,
        paths,
        [SdkLocalnetProgram::new(PROGRAM, path)],
    );
    for transaction in context.fixture.setup_transactions.clone() {
        if transaction.name == "seedTaker0Collateral" {
            let instructions = transaction
                .instructions
                .iter()
                .map(|source| {
                    let mut instruction = decode_fixture_instruction(source).unwrap();
                    if matches!(
                        source.name.as_str(),
                        "emberDepositTaker0" | "depositTaker0PhoenixCollateral"
                    ) {
                        assert_eq!(
                            &instruction.data[8..],
                            &10_000_000_000_000_u64.to_le_bytes()
                        );
                        instruction.data[8..].copy_from_slice(&1_200_000_000_u64.to_le_bytes());
                    }
                    instruction
                })
                .collect::<Vec<_>>();
            for instruction in instructions {
                context.send_instructions(
                    vec![instruction],
                    &transaction.signer_seeds[0],
                    &transaction.name,
                );
            }
        } else {
            context.send_fixture_transaction(&transaction.name);
        }
    }
    context.add_signer("lossle-keeper-one", 2_000_000);
    context.add_signer("lossle-keeper-two", 2_000_000);
    context
}

fn book(context: &SdkLocalnetContext) -> Pubkey {
    key(&context.market("SOL").orderbook)
}

fn policy_key(actor: &FixtureActor) -> Pubkey {
    Pubkey::find_program_address(
        &[POLICY_SEED, key(&actor.trader_account).as_ref()],
        &PROGRAM,
    )
    .0
}

fn policy(context: &SdkLocalnetContext, actor: &FixtureActor) -> Policy {
    borsh::from_slice(&context.svm.get_account(&policy_key(actor)).unwrap().data).unwrap()
}

fn delegate(context: &SdkLocalnetContext, actor: &FixtureActor) -> Pubkey {
    let raw = context
        .svm
        .get_account(&key(&actor.trader_account))
        .unwrap();
    Pubkey::new_from_array(
        *Trader::try_from_account_bytes(&raw.data)
            .unwrap()
            .header()
            .position_authority(),
    )
}

fn mandate(
    context: &SdkLocalnetContext,
    actor: &FixtureActor,
    executor: Pubkey,
    instruction: Mandate,
) -> Instruction {
    let mut accounts = vec![
        AccountMeta::new(executor, true),
        AccountMeta::new(policy_key(actor), false),
        AccountMeta::new(key(&actor.trader_account), false),
    ];
    if matches!(instruction, Mandate::Arm { .. }) {
        accounts.push(AccountMeta::new_readonly(SYSTEM, false));
    }
    accounts.extend([
        AccountMeta::new_readonly(PROD_PHOENIX_PROGRAM_ID, false),
        AccountMeta::new_readonly(PROD_PHOENIX_LOG_AUTHORITY, false),
        AccountMeta::new(PROD_PHOENIX_GLOBAL_CONFIGURATION, false),
    ]);
    if matches!(instruction, Mandate::Disarm { .. }) {
        accounts.push(AccountMeta::new_readonly(
            Pubkey::new_from_array(policy(context, actor).previous_delegate),
            false,
        ));
    } else {
        let addresses = &context.fixture.addresses;
        accounts.extend([
            AccountMeta::new_readonly(HAWKEYE_PROGRAM_ID, false),
            AccountMeta::new(key(&addresses.perp_asset_map), false),
            AccountMeta::new(book(context), false),
            AccountMeta::new(key(&context.market("SOL").spline), false),
        ]);
        for asset_id in [2, 0] {
            accounts.push(AccountMeta::new_readonly(
                derive_stop_loss_address(
                    &PROD_PHOENIX_PROGRAM_ID,
                    &key(&actor.trader_account),
                    asset_id,
                ),
                false,
            ));
        }
        accounts.extend(
            parse_pubkeys(&addresses.global_trader_index)
                .into_iter()
                .map(|address| AccountMeta::new(address, false)),
        );
        accounts.extend(
            parse_pubkeys(&addresses.active_trader_buffer)
                .into_iter()
                .map(|address| AccountMeta::new(address, false)),
        );
    }
    if matches!(instruction, Mandate::ExecuteApproved { .. }) {
        accounts.push(AccountMeta::new_readonly(key(&actor.pubkey), true));
    }
    Instruction {
        program_id: PROGRAM,
        accounts,
        data: borsh::to_vec(&instruction).unwrap(),
    }
}

fn native_order(
    context: &SdkLocalnetContext,
    actor: &FixtureActor,
    symbol: &str,
    side: Side,
    cap: u64,
    min: u64,
    price: Option<u64>,
    flags: OrderFlags,
) -> Instruction {
    let market = context.market(symbol);
    let addresses = &context.fixture.addresses;
    let mut order = MarketOrderParams::builder()
        .trader(key(&actor.pubkey))
        .trader_account(key(&actor.trader_account))
        .perp_asset_map(key(&addresses.perp_asset_map))
        .orderbook(key(&market.orderbook))
        .spline_collection(key(&market.spline))
        .global_trader_index(parse_pubkeys(&addresses.global_trader_index))
        .active_trader_buffer(parse_pubkeys(&addresses.active_trader_buffer))
        .side(side)
        .num_base_lots(cap)
        .min_base_lots_to_fill(min)
        .self_trade_behavior(SelfTradeBehavior::Abort)
        .match_limit(lossle::policy::MATCH_LIMIT)
        .order_flags(flags)
        .cancel_existing(false);
    if let Some(price) = price {
        order = order.price_in_ticks(price);
    }
    create_place_market_order_ix(order.build().unwrap())
        .unwrap()
        .into()
}

fn rotate_to(context: &mut SdkLocalnetContext, actor: &FixtureActor, position_authority: Pubkey) {
    let params = DelegateTraderParams::builder()
        .trader_wallet(key(&actor.pubkey))
        .trader_account(key(&actor.trader_account))
        .new_position_authority(position_authority)
        .build()
        .unwrap();
    let instruction = create_delegate_trader_ix(params).unwrap();
    context.send_instructions(
        vec![instruction.into()],
        &actor.seed,
        "owner rotates Phoenix authority",
    );
}

fn margin(context: &mut SdkLocalnetContext, actor: &FixtureActor) -> ViewMarginReturn {
    let addresses = &context.fixture.addresses;
    let instruction = create_hawkeye_view_margin_ix(HawkeyeTraderViewAccounts {
        phoenix_program_id: PROD_PHOENIX_PROGRAM_ID,
        global_config: PROD_PHOENIX_GLOBAL_CONFIGURATION,
        global_trader_index: parse_pubkeys(&addresses.global_trader_index),
        active_trader_buffer: parse_pubkeys(&addresses.active_trader_buffer),
        perp_asset_map: key(&addresses.perp_asset_map),
        trader: key(&actor.trader_account),
    });
    let result = context.send_instructions_with_metadata(
        vec![instruction.into()],
        "payer",
        "Hawkeye margin read",
    );
    assert_eq!(result.return_data.program_id, HAWKEYE_PROGRAM_ID);
    let HawkeyeReturnData::Margin(native) =
        decode_hawkeye_return_data(&result.return_data.data).unwrap()
    else {
        panic!("not Hawkeye ViewMargin")
    };
    native
}

fn cushion(native: ViewMarginReturn) -> i64 {
    native.effective_collateral_quote_lots
        - i64::try_from(native.maintenance_margin_quote_lots).unwrap()
}

fn snapshot(context: &SdkLocalnetContext, actor: &FixtureActor, maker: &FixtureActor) -> Value {
    let addresses = &context.fixture.addresses;
    let digest = |address| {
        context
            .svm
            .get_account(&address)
            .map(|account| format!("{:x}", Sha256::digest(account.data)))
    };
    json!({
        "policy": digest(policy_key(actor)),
        "trader": digest(key(&actor.trader_account)),
        "maker": digest(key(&maker.trader_account)),
        "book": digest(book(context)),
        "index": digest(key(&addresses.global_trader_index[0])),
        "active": digest(key(&addresses.active_trader_buffer[0])),
    })
}

fn wire(instructions: &[Instruction], payer: Pubkey) -> usize {
    let transaction = Transaction::new_unsigned(Message::new(instructions, Some(&payer)));
    bincode::serialized_size(&transaction).unwrap() as usize
}

fn limits(floor_ticks: u64, gain: u64) -> Limits {
    Limits {
        expiry_slot: 10_000,
        deep_bps: 11_500,
        trigger_bps: 13_000,
        shallow_lots: MIN_FILL,
        total_lots: TRIM_CAP + 1000,
        shallow_loss: 10_000_000,
        total_loss: 20_000_000,
        floor_ticks,
        min_lots: MIN_FILL,
        min_gain: gain,
    }
}

fn arm(context: &mut SdkLocalnetContext, actor: &FixtureActor, floor: u64, gain: u64) {
    let instruction = mandate(
        context,
        actor,
        key(&actor.pubkey),
        Mandate::Arm {
            expected_revision: 0,
            limits: limits(floor, gain),
        },
    );
    context.send_instructions(
        budget(instruction),
        &actor.seed,
        "arm policy with native rotation",
    );
    assert_eq!(delegate(context, actor), policy_key(actor));
    assert_eq!(policy(context, actor).revision, 1);
}

fn budget(instruction: Instruction) -> Vec<Instruction> {
    vec![
        ComputeBudgetInstruction::set_compute_unit_limit(COMPUTE_CAP),
        instruction,
    ]
}

fn book_trades(context: &SdkLocalnetContext) -> (u64, u64) {
    let raw = context.svm.get_account(&book(context)).unwrap();
    let decoded = Orderbook::try_from_account_bytes(&raw.data).unwrap();
    (
        decoded.header().trade_sequence_number().sequence_number,
        decoded.header().total_taker_quote_lot_fees().as_inner(),
    )
}

fn position_sample(context: &SdkLocalnetContext, actor: &FixtureActor) -> Value {
    let address = key(&actor.trader_account);
    let raw = context.svm.get_account(&address).unwrap();
    let trader = Trader::try_from_account_bytes(&raw.data).unwrap();
    let header = trader.header();
    let addresses = &context.fixture.addresses;
    let index_raw = context
        .svm
        .get_account(&key(&addresses.global_trader_index[0]))
        .unwrap();
    let active_raw = context
        .svm
        .get_account(&key(&addresses.active_trader_buffer[0]))
        .unwrap();
    let index = GlobalTraderIndex::try_from_account_buffers([index_raw.data.as_slice()]).unwrap();
    let active =
        ActiveTraderBuffer::try_from_account_buffers([active_raw.data.as_slice()]).unwrap();
    let book_raw = context.svm.get_account(&book(context)).unwrap();
    let sol = Orderbook::try_from_account_bytes(&book_raw.data)
        .unwrap()
        .header()
        .asset_id();
    let hot = index.index(&address);
    let position = match hot {
        Some(trader_id) => active
            .get_position(&TraderPositionId::new(NodePointer::new(trader_id), sol))
            .map(|entry| entry.position),
        None => trader
            .positions()
            .find(|(asset, _)| *asset == u64::from(sol))
            .map(|(_, entry)| entry.to_position()),
    };
    let state = index.get(&address).unwrap_or(header.trader_state);
    json!({
        "hot": hot.is_some(),
        "traderSequence": header.sequence_number().sequence_number,
        "traderSequenceSlot": header.sequence_number().last_update_slot,
        "globalPositionSequence": state.global_position_sequence_number,
        "coldGlobalPositionSequence": header.trader_state.global_position_sequence_number,
        "collateral": state.quote_lot_collateral.as_inner(),
        "marketSequence": book_trades(context).0,
        "sol": position.map(|position| json!({
            "lots": position.base_lot_position.as_inner(),
            "virtualQuote": position.virtual_quote_lot_position.as_inner(),
            "generation": position.position_sequence_number,
        })),
    })
}

fn export_workbench(
    context: &SdkLocalnetContext,
    actor: &FixtureActor,
    floor: u64,
    gain: u64,
    root: &Path,
) {
    let accounts_dir = root.join("accounts");
    fs::create_dir_all(&accounts_dir).unwrap();
    let addresses = &context.fixture.addresses;
    let keeper = "lossle-keeper-one";
    let mut keys = BTreeSet::from([context.signer_pubkey(keeper)]);
    for transaction in &context.fixture.setup_transactions {
        keys.extend(transaction.instructions.iter().flat_map(|instruction| {
            instruction
                .accounts
                .iter()
                .map(|account| key(&account.pubkey))
        }));
    }
    for address in keys {
        let Some(account) = context.svm.get_account(&address) else {
            continue;
        };
        if account.executable
            || account.owner.to_string().starts_with("Sysvar")
            || account.lamports == 0
        {
            continue;
        }
        fs::write(accounts_dir.join(format!("{address}.json")), serde_json::to_vec(&json!({ "pubkey": address.to_string(), "account": {
            "lamports": account.lamports, "owner": account.owner.to_string(), "data": [STANDARD.encode(account.data), "base64"], "executable": false, "rentEpoch": account.rent_epoch
        }})).unwrap()).unwrap();
    }
    for (name, seed) in [
        ("owner-keypair.json", actor.seed.as_str()),
        ("keeper-keypair.json", keeper),
    ] {
        let signer = Keypair::new_from_array(sdk_localnet_seed_bytes(
            &context.fixture.keypair_base_seed,
            seed,
        ));
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join(name))
            .unwrap();
        serde_json::to_writer(file, &signer.to_bytes().as_slice()).unwrap();
    }
    fs::write(root.join("keeper.json"), serde_json::to_vec_pretty(&json!({
        "rpc": "http://127.0.0.1:8899", "trader": actor.trader_account, "owner": actor.pubkey, "assets": addresses.perp_asset_map,
        "book": book(context).to_string(), "spline": context.market("SOL").spline,
        "index": addresses.global_trader_index[0], "active": addresses.active_trader_buffer[0], "keeperKeypair": root.join("keeper-keypair.json"),
        "fixtureFloorTicks": floor, "fixtureMinGainQuoteLots": gain,
    })).unwrap()).unwrap();
}

#[test]
#[ignore = "requires compiled Lossle ELF and pinned Phoenix fixture program ELFs"]
fn native_tie_depth_drift_rollback_and_revoke() {
    let mut context = setup();
    let actor = context.actor("taker0");
    let maker = context.actor("orderbookTrader");
    let drifter = context.actor("taker1");
    let venue_delegate = delegate(&context, &actor);
    for (symbol, lots) in [("SOL", SOL_OPEN), ("BTC", 100)] {
        let instruction = native_order(
            &context,
            &actor,
            symbol,
            Side::Bid,
            lots,
            lots,
            None,
            OrderFlags::None,
        );
        context.send_instructions(
            budget(instruction),
            &actor.seed,
            "open positions by matching fixture book",
        );
    }
    let floor = context.market("SOL").price_usd_to_ticks(149.50, 6);
    context.move_market_price_usd("SOL", 149.50);
    let healthy = margin(&mut context, &actor);
    assert_eq!(healthy.position_count, 2);
    let mut at_trigger = None;
    for btc_usd in (15_000..=100_000).rev().step_by(500) {
        context.move_market_price_usd("BTC", f64::from(btc_usd));
        let current = margin(&mut context, &actor);
        let equity = i128::from(current.effective_collateral_quote_lots);
        let maintenance = i128::from(current.maintenance_margin_quote_lots);
        if current.is_liquidatable == 0
            && equity > maintenance
            && equity * 10_000 < maintenance * 11_500
        {
            at_trigger = Some((btc_usd, current));
            break;
        }
    }
    let (btc_trigger, pre) = at_trigger
        .unwrap_or_else(|| panic!("calibrate fixture into the deep band; healthy={healthy:?}"));
    let shared = context.svm.clone();
    let shake = native_order(
        &context,
        &drifter,
        "SOL",
        Side::Ask,
        1000,
        1000,
        Some(floor),
        OrderFlags::None,
    );
    let bot = native_order(
        &context,
        &actor,
        "SOL",
        Side::Ask,
        TRIM_CAP + 1000,
        MIN_FILL,
        Some(floor),
        OrderFlags::ReduceOnly,
    );
    let before_book = book_trades(&context);
    let clean_bot = context.send_instructions_with_metadata(
        budget(bot.clone()),
        &actor.seed,
        "clean native baseline",
    );
    let clean_margin = margin(&mut context, &actor);
    let clean_gain = cushion(clean_margin) - cushion(pre);
    let (clean_sequence, clean_fees) = book_trades(&context);
    assert!(clean_sequence > before_book.0);
    context.svm = shared.clone();
    context.send_instructions(
        budget(shake.clone()),
        &drifter.seed,
        "competing order consumes maker depth",
    );
    let drift_book = book_trades(&context);
    let drift_bot = context.send_instructions_with_metadata(
        budget(bot),
        &actor.seed,
        "native baseline on thinner book",
    );
    let drift_margin = margin(&mut context, &actor);
    let drift_gain = cushion(drift_margin) - cushion(pre);
    let (drift_sequence, drift_fees) = book_trades(&context);
    assert!(drift_sequence > drift_book.0);
    assert!(
        clean_gain > drift_gain && clean_gain > 0,
        "clean={clean_gain}; drift={drift_gain}"
    );
    let gain = u64::try_from(clean_gain.min((clean_gain + drift_gain.max(0)) / 2).max(1)).unwrap();
    assert!(i128::from(gain) > i128::from(drift_gain));

    context.svm = shared.clone();
    arm(&mut context, &actor, floor, gain);
    context.move_market_price_usd("BTC", f64::from(btc_trigger + 1));
    context.move_market_price_usd("BTC", f64::from(btc_trigger));
    let armed = context.svm.clone();
    let keeper_seed = "lossle-keeper-one";
    let payer = context.signer_pubkey(keeper_seed);
    let execute = budget(mandate(
        &context,
        &actor,
        payer,
        Mandate::Execute {
            expected_revision: 1,
        },
    ));
    let size = wire(&execute, payer);
    assert!(size <= WIRE_LIMIT);
    let before_fee = context.svm.get_balance(&payer).unwrap();
    let clean = context.send_instructions_with_metadata(
        execute.clone(),
        keeper_seed,
        "Lossle accepts useful partial",
    );
    let confirmed = policy(&context, &actor);
    let clean_fee = before_fee - context.svm.get_balance(&payer).unwrap();
    assert_eq!(confirmed.status, Status::Consumed);
    assert_eq!(confirmed.last_fill.filled_lots, 4000);
    assert_eq!(confirmed.last_fill.cushion_gain as i64, clean_gain);
    assert_eq!(
        confirmed.last_fill.after.equity,
        clean_margin.effective_collateral_quote_lots
    );
    assert!(clean.compute_units_consumed <= u64::from(COMPUTE_CAP));

    for (fresh_symbol, stale_symbol, price, approved) in [
        ("SOL", "BTC", 149.50, false),
        ("BTC", "SOL", f64::from(btc_trigger), true),
    ] {
        context.svm = armed.clone();
        context.svm.warp_to_slot(100);
        context.update_oracle_prices(&[FixtureOraclePriceUpdate::mark_and_spot_usd(
            fresh_symbol,
            price,
        )]);
        let assets = context
            .svm
            .get_account(&key(&context.fixture.addresses.perp_asset_map))
            .unwrap();
        let asset_map = PerpAssetMap::try_from_account_bytes(&assets.data).unwrap();
        let mark_slot = |symbol| {
            asset_map
                .find_by_symbol(symbol)
                .unwrap()
                .unwrap()
                .metadata
                .oracle_price()
                .mark_price
                .price
                .slot
        };
        assert_eq!(mark_slot(fresh_symbol), 100);
        assert!(100 - mark_slot(stale_symbol) > 32);
        let attempt = if approved {
            budget(mandate(
                &context,
                &actor,
                payer,
                Mandate::ExecuteApproved {
                    expected_revision: 1,
                    approved_trade_sequence: book_trades(&context).0,
                },
            ))
        } else {
            execute.clone()
        };
        let before = snapshot(&context, &actor, &maker);
        let refused = context
            .try_send_instructions_with_metadata(attempt, keeper_seed)
            .expect_err("a fresh mark for only one market is insufficient");
        assert_eq!(
            refused.err,
            TransactionError::InstructionError(
                1,
                InstructionError::Custom(Rejection::StaleMark as u32)
            ),
            "{}",
            refused.meta.logs.join("\n"),
        );
        assert_eq!(before, snapshot(&context, &actor, &maker));
    }

    context.svm = armed.clone();
    context.send_instructions(
        budget(shake),
        &drifter.seed,
        "same competing order consumes maker depth",
    );
    let before = snapshot(&context, &actor, &maker);
    let before_fee = context.svm.get_balance(&payer).unwrap();
    let rollback = context
        .try_send_instructions_with_metadata(execute.clone(), keeper_seed)
        .expect_err("thin partial must fail postcondition");
    let failed_fee = before_fee - context.svm.get_balance(&payer).unwrap();
    let after = snapshot(&context, &actor, &maker);
    assert_eq!(
        rollback.err,
        TransactionError::InstructionError(1, InstructionError::Custom(Rejection::Cushion as u32)),
        "{}",
        rollback.meta.logs.join("\n")
    );
    assert!(
        rollback
            .meta
            .logs
            .iter()
            .any(|entry| entry.contains("lossle: native IOC returned"))
    );
    assert_eq!(before, after);
    let approve_thin = mandate(
        &context,
        &actor,
        payer,
        Mandate::ExecuteApproved {
            expected_revision: 1,
            approved_trade_sequence: book_trades(&context).0,
        },
    );
    let failed_approval = context
        .try_send_instructions_with_metadata(budget(approve_thin), keeper_seed)
        .expect_err("owner approval must not bypass the cushion floor");
    assert_eq!(failed_approval.err, rollback.err);
    assert!(
        failed_approval
            .meta
            .logs
            .iter()
            .any(|entry| entry.contains("lossle: native IOC returned"))
    );
    assert_eq!(before, snapshot(&context, &actor, &maker));
    let rollback_hashes = before;

    context.svm = armed.clone();
    let second_seed = "lossle-keeper-two";
    let second = context.signer_pubkey(second_seed);
    let second_execute = budget(mandate(
        &context,
        &actor,
        second,
        Mandate::Execute {
            expected_revision: 1,
        },
    ));
    context.send_instructions(
        second_execute,
        second_seed,
        "independent second keeper succeeds",
    );
    assert_eq!(policy(&context, &actor).last_fill, confirmed.last_fill);

    context.svm = armed.clone();
    let revoke = mandate(
        &context,
        &actor,
        key(&actor.pubkey),
        Mandate::Disarm {
            expected_revision: 1,
        },
    );
    context.send_instructions(
        budget(revoke),
        &actor.seed,
        "owner revokes policy and restores prior delegate",
    );
    assert_eq!(delegate(&context, &actor), venue_delegate);
    assert_eq!(policy(&context, &actor).status, Status::Revoked);
    let error = context
        .try_send_instructions_with_metadata(execute, keeper_seed)
        .unwrap_err();
    assert_eq!(
        error.err,
        TransactionError::InstructionError(1, InstructionError::Custom(Rejection::Revision as u32))
    );

    context.svm = armed.clone();
    rotate_to(&mut context, &actor, key(&actor.pubkey));
    let before = snapshot(&context, &actor, &maker);
    let execute = mandate(
        &context,
        &actor,
        payer,
        Mandate::Execute {
            expected_revision: 1,
        },
    );
    let failure = context
        .try_send_instructions_with_metadata(budget(execute), keeper_seed)
        .unwrap_err();
    assert_eq!(
        failure.err,
        TransactionError::InstructionError(1, InstructionError::Custom(Rejection::Delegate as u32))
    );
    assert_eq!(before, snapshot(&context, &actor, &maker));

    context.svm = armed;
    let previously_armed = policy(&context, &actor);
    let armed_position = position_sample(&context, &actor);
    context.svm.warp_to_slot(5);
    rotate_to(&mut context, &actor, key(&actor.pubkey));
    assert_eq!(armed_position, position_sample(&context, &actor));
    context.move_market_price_usd("BTC", 100_000.0);
    let unmodified = context.svm.clone();
    let partial = native_order(
        &context,
        &actor,
        "SOL",
        Side::Ask,
        500,
        500,
        None,
        OrderFlags::ReduceOnly,
    );
    context.send_instructions(budget(partial), &actor.seed, "owner manually trims SOL");
    let partial_position = position_sample(&context, &actor);
    assert_eq!(partial_position["sol"]["lots"], SOL_OPEN - 500);
    assert_eq!(
        partial_position["sol"]["generation"],
        armed_position["sol"]["generation"]
    );
    assert_eq!(
        partial_position["globalPositionSequence"],
        armed_position["globalPositionSequence"]
    );
    rotate_to(&mut context, &actor, policy_key(&actor));
    let stale = mandate(
        &context,
        &actor,
        payer,
        Mandate::Execute {
            expected_revision: 1,
        },
    );
    let failure = context
        .try_send_instructions_with_metadata(budget(stale), keeper_seed)
        .unwrap_err();
    assert_eq!(
        failure.err,
        TransactionError::InstructionError(
            1,
            InstructionError::Custom(Rejection::PositionChanged as u32)
        )
    );
    context.svm = unmodified;
    let close = native_order(
        &context,
        &actor,
        "SOL",
        Side::Ask,
        SOL_OPEN,
        SOL_OPEN,
        None,
        OrderFlags::ReduceOnly,
    );
    context.send_instructions(budget(close), &actor.seed, "owner fully closes SOL");
    let flat = position_sample(&context, &actor);
    assert!(flat["sol"].is_null());
    assert_ne!(
        flat["globalPositionSequence"],
        armed_position["globalPositionSequence"]
    );
    let levels = context
        .fixture
        .setup_transactions
        .iter()
        .flat_map(|transaction| &transaction.instructions)
        .find(|instruction| instruction.name == "placeSOLMakerLevels")
        .unwrap();
    let reset = decode_fixture_instruction(levels).unwrap();
    context.send_instructions(
        budget(reset),
        &maker.seed,
        "replenish native SOL maker levels",
    );
    let reopen = native_order(
        &context,
        &actor,
        "SOL",
        Side::Bid,
        SOL_OPEN,
        SOL_OPEN,
        None,
        OrderFlags::None,
    );
    context.send_instructions(
        budget(reopen),
        &actor.seed,
        "owner reopens identical SOL size",
    );
    let reopened = position_sample(&context, &actor);
    for field in ["traderSequence", "traderSequenceSlot"] {
        assert_eq!(armed_position[field], reopened[field], "{field}");
    }
    for field in ["lots", "virtualQuote"] {
        assert_eq!(
            armed_position["sol"][field], reopened["sol"][field],
            "{field}"
        );
    }
    assert_ne!(
        armed_position["sol"]["generation"],
        reopened["sol"]["generation"]
    );
    assert_ne!(
        flat["globalPositionSequence"],
        reopened["globalPositionSequence"]
    );
    println!(
        "witness lifecycle {}",
        json!({
            "armed": armed_position,
            "partial": partial_position,
            "flat": flat,
            "reopened": reopened,
        })
    );
    assert!(
        book_trades(&context).0 - previously_armed.witness.sol_trade_sequence >= 2,
        "a native close and reopen must consume at least two SOL trade events"
    );
    rotate_to(&mut context, &actor, policy_key(&actor));
    context.move_market_price_usd("BTC", f64::from(btc_trigger));
    let paired = snapshot(&context, &actor, &maker);
    let stale = mandate(
        &context,
        &actor,
        payer,
        Mandate::Execute {
            expected_revision: 1,
        },
    );
    let failure = context
        .try_send_instructions_with_metadata(budget(stale), keeper_seed)
        .unwrap_err();
    assert_eq!(
        failure.err,
        TransactionError::InstructionError(
            1,
            InstructionError::Custom(Rejection::PositionChanged as u32)
        ),
        "{}",
        failure.meta.logs.join("\n")
    );
    assert_eq!(paired, snapshot(&context, &actor, &maker));
    let approve_reopen = mandate(
        &context,
        &actor,
        payer,
        Mandate::ExecuteApproved {
            expected_revision: 1,
            approved_trade_sequence: book_trades(&context).0,
        },
    );
    let fresh_approval = context
        .try_send_instructions_with_metadata(budget(approve_reopen), keeper_seed)
        .unwrap_err();
    assert_eq!(fresh_approval.err, failure.err);
    assert_eq!(paired, snapshot(&context, &actor, &maker));

    context.svm = shared.clone();
    arm(&mut context, &actor, floor, gain);
    let before_activity = position_sample(&context, &actor);
    let mut first_refusal = None;
    for lots in 1..=8 {
        let competing_order = native_order(
            &context,
            &drifter,
            "SOL",
            if lots % 2 == 0 { Side::Bid } else { Side::Ask },
            lots,
            lots,
            None,
            OrderFlags::None,
        );
        let before_trade = book_trades(&context).0;
        context.send_instructions(
            budget(competing_order),
            &drifter.seed,
            "unrelated SOL trade",
        );
        assert_eq!(book_trades(&context).0 - before_trade, 1);
        let control = context.svm.clone();
        let attempt = mandate(
            &context,
            &actor,
            payer,
            Mandate::Execute {
                expected_revision: 1,
            },
        );
        match context.try_send_instructions_with_metadata(budget(attempt), keeper_seed) {
            Ok(_) => assert!(first_refusal.is_none()),
            Err(failure) => {
                assert_eq!(
                    failure.err,
                    TransactionError::InstructionError(
                        1,
                        InstructionError::Custom(Rejection::PositionChanged as u32)
                    ),
                    "{}",
                    failure.meta.logs.join("\n")
                );
                first_refusal.get_or_insert(lots);
            }
        }
        context.svm = control;
    }
    let after_activity = position_sample(&context, &actor);
    for field in [
        "traderSequence",
        "globalPositionSequence",
        "collateral",
        "sol",
    ] {
        assert_eq!(before_activity[field], after_activity[field], "{field}");
    }
    assert_eq!(first_refusal, Some(2));
    let stress_pre = margin(&mut context, &actor);
    let snapshot_with_activity = context.svm.clone();
    let approved_sequence = book_trades(&context).0;
    let approval = |context: &SdkLocalnetContext, sequence| {
        mandate(
            context,
            &actor,
            payer,
            Mandate::ExecuteApproved {
                expected_revision: 1,
                approved_trade_sequence: sequence,
            },
        )
    };
    let mut unsigned = approval(&context, approved_sequence);
    unsigned.accounts.last_mut().unwrap().is_signer = false;
    let mut wrong_owner = approval(&context, approved_sequence);
    wrong_owner.accounts.last_mut().unwrap().pubkey = key(&drifter.pubkey);
    for (attempt, reason) in [
        (unsigned, Rejection::Authority),
        (wrong_owner, Rejection::Authority),
        (
            approval(&context, approved_sequence - 1),
            Rejection::PositionChanged,
        ),
    ] {
        let before = snapshot(&context, &actor, &maker);
        let failure = context
            .try_send_instructions_with_metadata(budget(attempt), keeper_seed)
            .unwrap_err();
        assert_eq!(
            failure.err,
            TransactionError::InstructionError(1, InstructionError::Custom(reason as u32))
        );
        assert_eq!(before, snapshot(&context, &actor, &maker));
    }
    let approved = budget(approval(&context, approved_sequence));
    let approved_wire = wire(&approved, payer);
    assert!(approved_wire <= WIRE_LIMIT);
    let approved_meta = context.send_instructions_with_metadata(
        approved,
        keeper_seed,
        "owner-approved trim after eight unrelated matches",
    );
    let approved_policy = policy(&context, &actor);
    assert_eq!(approved_policy.limits, limits(floor, gain));
    assert_eq!(approved_policy.revision, 1);
    assert_eq!(approved_policy.status, Status::Consumed);
    assert_eq!(
        approved_policy.used_lots,
        approved_policy.last_fill.filled_lots
    );
    assert_eq!(
        approved_policy.used_loss,
        approved_policy.last_fill.charged_loss
    );
    context.svm = snapshot_with_activity;
    rotate_to(&mut context, &actor, key(&actor.pubkey));
    let stress_bot = native_order(
        &context,
        &actor,
        "SOL",
        Side::Ask,
        TRIM_CAP + 1000,
        MIN_FILL,
        Some(floor),
        OrderFlags::ReduceOnly,
    );
    context.send_instructions(
        budget(stress_bot),
        &actor.seed,
        "native control on active book",
    );
    let stress_gain = cushion(margin(&mut context, &actor)) - cushion(stress_pre);
    let stress_fill = SOL_OPEN
        - position_sample(&context, &actor)["sol"]["lots"]
            .as_u64()
            .unwrap();
    assert!(stress_fill >= MIN_FILL && stress_gain >= i64::try_from(gain).unwrap());
    assert_eq!(approved_policy.last_fill.filled_lots, stress_fill);
    assert_eq!(
        approved_policy.last_fill.cushion_gain,
        u64::try_from(stress_gain).unwrap()
    );
    let active_market = json!({
            "unrelatedTrades": 8,
            "firstRefusal": first_refusal,
            "nativeFillLots": stress_fill,
            "nativeCushionGain": stress_gain,
            "approvedFillLots": approved_policy.last_fill.filled_lots,
            "approvedCushionGain": approved_policy.last_fill.cushion_gain,
            "approvedComputeUnits": approved_meta.compute_units_consumed,
            "approvedWireBytes": approved_wire,
    });
    println!(
        "witness active market {}",
        json!({ "outcome": active_market, "before": before_activity, "after": after_activity })
    );

    let workbench = shared.clone();
    context.svm = shared;
    arm(&mut context, &actor, floor, 1);
    context.move_market_price_usd("BTC", f64::from(btc_trigger + 1_500));
    let shallow = mandate(
        &context,
        &actor,
        payer,
        Mandate::Execute {
            expected_revision: 1,
        },
    );
    context.send_instructions(
        budget(shallow),
        keeper_seed,
        "shallow fill uses exactly minimum lots",
    );
    let reserved = policy(&context, &actor);
    assert_eq!(
        (reserved.status, reserved.used_lots),
        (Status::Reserved, MIN_FILL)
    );
    assert_eq!(reserved.limits.total_lots - reserved.used_lots, MIN_FILL);

    if let Some(path) = env::var_os("LOSSLE_WORKBENCH_DIR") {
        context.svm = workbench;
        export_workbench(&context, &actor, floor, gain, Path::new(&path));
    }

    let receipt = json!({
        "kind": "lossle-native-litesvm-v1", "environment": "local LiteSVM; no public transaction", "release": env!("CARGO_PKG_VERSION"),
        "policy": policy_key(&actor).to_string(), "revision": 1, "quoteDecimals": 6, "solLotDecimals": 2, "wireBytes": size,
        "trigger": { "equity": pre.effective_collateral_quote_lots, "maintenance": pre.maintenance_margin_quote_lots },
        "mandate": { "floorTicks": floor, "minLots": MIN_FILL, "maxLots": TRIM_CAP + 1000, "minGain": gain },
        "tie": { "lots": confirmed.last_fill.filled_lots, "cushionGain": clean_gain, "slot": confirmed.last_fill.slot, "equityAfter": clean_margin.effective_collateral_quote_lots, "maintenanceAfter": clean_margin.maintenance_margin_quote_lots, "nativeTakerFeeQuoteLots": clean_fees - before_book.1, "policyLoss": confirmed.used_loss, "botCompute": clean_bot.compute_units_consumed, "lossleCompute": clean.compute_units_consumed, "keeperFeeLamports": clean_fee },
        "depthDrift": { "baselineCushionGain": drift_gain, "baselineEquityAfter": drift_margin.effective_collateral_quote_lots, "baselineMaintenanceAfter": drift_margin.maintenance_margin_quote_lots, "matchSequenceIncrease": drift_sequence - drift_book.0, "baselineTakerFeeQuoteLots": drift_fees - drift_book.1, "botCompute": drift_bot.compute_units_consumed, "lossleCompute": rollback.meta.compute_units_consumed, "keeperFeeLamports": failed_fee, "reason": "Cushion", "matchedCpiReturned": true, "confirmedFill": false, "beforeHashes": rollback_hashes, "rollbackHashesUnchanged": true },
        "authority": { "secondKeeperSucceeded": true, "ownerRevoked": true, "nativeRotationStopsExecution": true, "sameSizeReopenRejected": true, "markOnlyChangesKeepMandateValid": true },
        "activeMarket": active_market,
        "reserve": { "shallowMinimumLots": reserved.used_lots, "lotsReservedForDeep": reserved.limits.total_lots - reserved.used_lots, "lossReservedForDeep": reserved.limits.total_loss - reserved.used_loss }
    });
    if let Some(path) = env::var_os("LOSSLE_EVIDENCE") {
        std::fs::write(
            path,
            format!("{}\n", serde_json::to_string_pretty(&receipt).unwrap()),
        )
        .unwrap();
    }
    println!("{}", receipt);
}
