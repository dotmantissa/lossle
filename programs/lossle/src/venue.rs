use phoenix_rise_accounts::{
    active_trader_buffer::ActiveTraderBuffer,
    global_config::GlobalConfig,
    global_trader_index::GlobalTraderIndex,
    orderbook::Orderbook,
    pda::{derive_spline_collection_address, derive_stop_loss_address},
    perp_asset_map::PerpAssetMap,
    trader::{Trader, TraderHeader},
};
use phoenix_rise_ix::{
    PhoenixInstruction,
    constants::{
        PROD_PHOENIX_GLOBAL_CONFIGURATION, PROD_PHOENIX_LOG_AUTHORITY, PROD_PHOENIX_PROGRAM_ID,
    },
    cpi::{
        CpiScratch,
        hawkeye::ViewMargin,
        phoenix::{PlaceMarketOrderArgs, PlaceMarketOrderDelegated},
    },
    hawkeye::HAWKEYE_PROGRAM_ID,
    types::{OrderFlags, SelfTradeBehavior, Side},
};
use pinocchio::{
    ProgramResult,
    account_info::AccountInfo,
    cpi,
    instruction::{AccountMeta, Instruction, Signer},
    program_error::ProgramError,
};
use solana_pubkey::Pubkey;

use crate::policy::{Exposure, MATCH_LIMIT, Margin, Order, Rejection, Witness};

const MAX_ACTIVE_ENTRIES: usize = 128;
const MAX_MARK_AGE_SLOTS: u64 = 32;
const PHOENIX: [u8; 32] = PROD_PHOENIX_PROGRAM_ID.to_bytes();

pub struct Venue<'a> {
    trader: &'a AccountInfo,
    phoenix: &'a AccountInfo,
    log: &'a AccountInfo,
    global: &'a AccountInfo,
    hawkeye: &'a AccountInfo,
    assets: &'a AccountInfo,
    pub book: &'a AccountInfo,
    splines: &'a AccountInfo,
    index: &'a [AccountInfo],
    active: &'a [AccountInfo],
    sol: u32,
    btc: u32,
}

impl<'a> Venue<'a> {
    pub fn load(
        trader: &'a AccountInfo,
        accounts: &'a [AccountInfo],
    ) -> Result<Self, ProgramError> {
        let [
            phoenix,
            log,
            global,
            hawkeye,
            assets,
            book,
            splines,
            sol_stop,
            btc_stop,
            arenas @ ..,
        ] = accounts
        else {
            return Err(ProgramError::NotEnoughAccountKeys);
        };
        if arenas.len() != 2 {
            return Err(Rejection::Unsupported.into());
        }
        check_phoenix(phoenix, log, global)?;
        if hawkeye.key() != HAWKEYE_PROGRAM_ID.as_array() || !hawkeye.executable() {
            return Err(ProgramError::IncorrectProgramId);
        }
        for account in [trader, assets, book, splines, &arenas[0], &arenas[1]] {
            if !account.is_owned_by(&PHOENIX) {
                return Err(ProgramError::IllegalOwner);
            }
        }
        let config = GlobalConfig::try_from_account_bytes(&global.try_borrow_data()?)
            .map_err(venue_error)?;
        if config.account_key() != *global.key()
            || config.perp_asset_map_key() != *assets.key()
            || config.global_trader_index_header_key() != *arenas[0].key()
            || config.active_trader_buffer_header_key() != *arenas[1].key()
        {
            return Err(Rejection::Unsupported.into());
        }
        let data = assets.try_borrow_data()?;
        let map = PerpAssetMap::try_from_account_bytes(&data).map_err(venue_error)?;
        let sol = map
            .find_by_symbol("SOL")
            .map_err(venue_error)?
            .ok_or(Rejection::Unsupported)?;
        let btc = map
            .find_by_symbol("BTC")
            .map_err(venue_error)?
            .ok_or(Rejection::Unsupported)?;
        let sol = sol.metadata.static_market_params();
        let btc = btc.metadata.static_market_params();
        if sol.market_account != *book.key()
            || sol.asset_id() == btc.asset_id()
            || derive_spline_collection_address(
                &PROD_PHOENIX_PROGRAM_ID,
                &Pubkey::new_from_array(*book.key()),
            )
            .as_array()
                != splines.key()
        {
            return Err(Rejection::Unsupported.into());
        }
        for (stop, asset) in [(sol_stop, sol), (btc_stop, btc)] {
            let address = derive_stop_loss_address(
                &PROD_PHOENIX_PROGRAM_ID,
                &Pubkey::new_from_array(*trader.key()),
                u64::from(asset.asset_id()),
            );
            if address.as_array() != stop.key() || stop.data_len() != 0 {
                return Err(Rejection::Unsupported.into());
            }
        }
        let book_data = book.try_borrow_data()?;
        let orderbook = Orderbook::try_from_account_bytes(&book_data).map_err(venue_error)?;
        if orderbook.header().asset_id() != sol.asset_id()
            || !orderbook
                .header()
                .asset_symbol()
                .map_err(venue_error)?
                .matches("SOL")
        {
            return Err(Rejection::Unsupported.into());
        }
        Ok(Self {
            trader,
            phoenix,
            log,
            global,
            hawkeye,
            assets,
            book,
            splines,
            index: &arenas[..1],
            active: &arenas[1..],
            sol: sol.asset_id(),
            btc: btc.asset_id(),
        })
    }

    pub fn exposure(&self) -> Result<Exposure, ProgramError> {
        let data = self.trader.try_borrow_data()?;
        let trader = Trader::try_from_account_bytes(&data).map_err(venue_error)?;
        let header = trader.header();
        validate_trader(self.trader, header)?;
        if header
            .conditional_order_bits()
            .iter()
            .any(|byte| *byte != 0)
            || header.num_markets_with_splines() != 0
            || header.is_frozen()
        {
            return Err(Rejection::Unsupported.into());
        }
        let index_data = self.index[0].try_borrow_data()?;
        let index =
            GlobalTraderIndex::try_from_account_buffers([&index_data[..]]).map_err(venue_error)?;
        let active_data = self.active[0].try_borrow_data()?;
        let active = ActiveTraderBuffer::try_from_account_buffers([&active_data[..]])
            .map_err(venue_error)?;
        if index.header().account_count() != 1
            || active.header().account_count() != 1
            || active.len() > MAX_ACTIVE_ENTRIES
        {
            return Err(Rejection::Unsupported.into());
        }
        let book_data = self.book.try_borrow_data()?;
        let book = Orderbook::try_from_account_bytes(&book_data).map_err(venue_error)?;
        let mut witness = Witness {
            trader_sequence: header.sequence_number().sequence_number,
            sol_trade_sequence: book.header().trade_sequence_number().sequence_number,
            ..Witness::default()
        };
        let mut add = |asset, lots: i64, generation| -> ProgramResult {
            let (balance, sequence) = if asset == self.sol {
                (&mut witness.selected_lots, &mut witness.selected_generation)
            } else if asset == self.btc {
                (&mut witness.other_lots, &mut witness.other_generation)
            } else {
                return Err(Rejection::Unsupported.into());
            };
            if *balance != 0 || lots <= 0 {
                return Err(Rejection::Unsupported.into());
            }
            *balance = lots as u64;
            *sequence = generation;
            Ok(())
        };
        let key = Pubkey::new_from_array(*self.trader.key());
        if let Some(trader_id) = index.index(&key) {
            for id in active.iter_entry_ids(trader_id) {
                let entry = active.get_position(&id).ok_or(Rejection::Unsupported)?;
                if entry.has_open_orders() {
                    return Err(Rejection::Unsupported.into());
                }
                add(
                    id.asset_id(),
                    entry.position.base_lot_position.as_inner(),
                    entry.position.position_sequence_number,
                )?;
            }
        } else {
            if trader.raw_len() != 2 || header.is_hot() {
                return Err(Rejection::Unsupported.into());
            }
            for (asset, entry) in trader.positions() {
                add(
                    u32::try_from(asset).map_err(venue_error)?,
                    entry.base_lot_position().as_inner(),
                    entry.position_sequence_number(),
                )?;
            }
        }
        if witness.selected_lots == 0 || witness.other_lots == 0 {
            return Err(Rejection::Unsupported.into());
        }
        Ok(Exposure {
            owner: *header.authority(),
            delegate: *header.position_authority(),
            witness,
        })
    }

    fn require_fresh_marks(&self, slot: u64) -> ProgramResult {
        let data = self.assets.try_borrow_data()?;
        let map = PerpAssetMap::try_from_account_bytes(&data).map_err(venue_error)?;
        for symbol in ["SOL", "BTC"] {
            let asset = map
                .find_by_symbol(symbol)
                .map_err(venue_error)?
                .ok_or(Rejection::Unsupported)?;
            let mark_slot = asset.metadata.oracle_price().mark_price.price.slot;
            if slot
                .checked_sub(mark_slot)
                .is_none_or(|age| age > MAX_MARK_AGE_SLOTS)
            {
                return Err(Rejection::StaleMark.into());
            }
        }
        Ok(())
    }

    pub fn margin(&self, slot: u64) -> Result<Margin, ProgramError> {
        self.require_fresh_marks(slot)?;
        let view = ViewMargin {
            hawkeye_program: self.hawkeye,
            phoenix_program: self.phoenix,
            global_config: self.global,
            global_trader_index: self.index,
            active_trader_buffer: self.active,
            perp_asset_map: self.assets,
            trader: self.trader,
        };
        let native = view.invoke_and_decode(&mut CpiScratch::<8, 8>::new(self.hawkeye))?;
        if native.position_count != 2 || native.is_liquidatable > 1 {
            return Err(Rejection::Unsupported.into());
        }
        Ok(Margin {
            equity: native.effective_collateral_quote_lots,
            maintenance: native.maintenance_margin_quote_lots,
            native_liquidatable: native.is_liquidatable != 0,
        })
    }

    pub fn rotate(&self, owner: &AccountInfo, next: &AccountInfo) -> ProgramResult {
        rotate(
            self.phoenix,
            self.log,
            self.global,
            owner,
            self.trader,
            next,
        )
    }

    pub fn reduce(
        &self,
        delegate: &'a AccountInfo,
        signer: Signer,
        order: Order,
        last_valid_slot: u64,
    ) -> ProgramResult {
        let market = PlaceMarketOrderDelegated {
            phoenix_program: self.phoenix,
            log_authority: self.log,
            global_config: self.global,
            trader_wallet: delegate,
            permission_account: delegate,
            trader_account: self.trader,
            perp_asset_map: self.assets,
            global_trader_index: self.index,
            active_trader_buffer: self.active,
            orderbook: self.book,
            spline_collection: self.splines,
        };
        market.invoke_signed(
            PlaceMarketOrderArgs {
                side: Side::Ask,
                price_in_ticks: Some(order.floor_ticks),
                num_base_lots: order.cap_lots,
                num_quote_lots: None,
                min_base_lots_to_fill: order.min_lots,
                min_quote_lots_to_fill: 0,
                self_trade_behavior: SelfTradeBehavior::Abort,
                match_limit: Some(MATCH_LIMIT),
                client_order_id: 0,
                last_valid_slot: Some(last_valid_slot),
                order_flags: OrderFlags::ReduceOnly,
                cancel_existing: false,
            },
            &[signer],
            &mut CpiScratch::<16, { PlaceMarketOrderDelegated::MAX_DATA_LEN }>::new(self.phoenix),
        )
    }
}

pub fn trader_header(trader: &AccountInfo) -> Result<TraderHeader, ProgramError> {
    if !trader.is_owned_by(&PHOENIX) {
        return Err(ProgramError::IllegalOwner);
    }
    let data = trader.try_borrow_data()?;
    let parsed = Trader::try_from_account_bytes(&data).map_err(venue_error)?;
    let header = *parsed.header();
    validate_trader(trader, &header)?;
    Ok(header)
}

fn validate_trader(trader: &AccountInfo, header: &TraderHeader) -> ProgramResult {
    let pda = Pubkey::find_program_address(
        &[
            b"trader",
            header.authority(),
            &[header.trader_pda_index(), 0],
        ],
        &PROD_PHOENIX_PROGRAM_ID,
    )
    .0;
    if header.trader_subaccount_index() != 0
        || header.key() != trader.key()
        || pda.as_array() != trader.key()
    {
        return Err(Rejection::Unsupported.into());
    }
    Ok(())
}

fn check_phoenix(phoenix: &AccountInfo, log: &AccountInfo, global: &AccountInfo) -> ProgramResult {
    if phoenix.key() != &PHOENIX
        || !phoenix.executable()
        || log.key() != PROD_PHOENIX_LOG_AUTHORITY.as_array()
        || global.key() != PROD_PHOENIX_GLOBAL_CONFIGURATION.as_array()
        || !global.is_owned_by(&PHOENIX)
    {
        return Err(ProgramError::IncorrectProgramId);
    }
    Ok(())
}

pub fn rotate(
    phoenix: &AccountInfo,
    log: &AccountInfo,
    global: &AccountInfo,
    owner: &AccountInfo,
    trader: &AccountInfo,
    next: &AccountInfo,
) -> ProgramResult {
    check_phoenix(phoenix, log, global)?;
    let metas = [
        AccountMeta::readonly(phoenix.key()),
        AccountMeta::readonly(log.key()),
        AccountMeta::readonly(global.key()),
        AccountMeta::readonly_signer(owner.key()),
        AccountMeta::writable(trader.key()),
        AccountMeta::readonly(next.key()),
    ];
    let data = PhoenixInstruction::DelegateTrader.discriminant();
    cpi::slice_invoke(
        &Instruction {
            program_id: phoenix.key(),
            accounts: &metas,
            data: &data,
        },
        &[phoenix, log, global, owner, trader, next],
    )
}

fn venue_error(_: impl core::fmt::Debug) -> ProgramError {
    Rejection::Venue.into()
}
