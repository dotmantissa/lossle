use borsh::BorshSerialize;
use pinocchio::account_info::AccountInfo;
use pinocchio::instruction::{Seed, Signer};
use pinocchio::program_error::ProgramError;
use pinocchio::sysvars::{Sysvar, clock::Clock, rent::Rent};
use pinocchio::{ProgramResult, cpi, entrypoint, msg};
use pinocchio_system::{
    ID as SYSTEM,
    instructions::{Allocate, Assign, Transfer},
};
use solana_pubkey::Pubkey;

use crate::policy::{
    Instruction, Key, POLICY_SEED, POLICY_SIZE, POLICY_TAG, Policy, Rejection, Status,
};
use crate::venue::{Venue, rotate, trader_header};

pub const ID: Key = [
    0x4e, 0xeb, 0xf0, 0x72, 0xc4, 0x61, 0xb6, 0xfa, 0x82, 0xdf, 0x81, 0x72, 0x0b, 0x75, 0xd9, 0x4b,
    0x0a, 0x01, 0x96, 0x48, 0x8f, 0x4e, 0xae, 0x3d, 0x46, 0x00, 0xcb, 0x89, 0xb4, 0x6a, 0x91, 0x16,
];

entrypoint!(process_instruction);

impl From<Rejection> for ProgramError {
    fn from(value: Rejection) -> Self {
        Self::Custom(value as u32)
    }
}

pub fn process_instruction(program: &Key, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    if program != &ID {
        return Err(ProgramError::IncorrectProgramId);
    }
    let [actor, rule, trader, tail @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !actor.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if !rule.is_writable() {
        return Err(ProgramError::InvalidAccountData);
    }
    let (address, bump) =
        Pubkey::find_program_address(&[POLICY_SEED, trader.key()], &Pubkey::new_from_array(ID));
    if address.as_array() != rule.key() {
        return Err(ProgramError::InvalidSeeds);
    }
    let bump = [bump];
    let seeds = [
        Seed::from(POLICY_SEED),
        Seed::from(trader.key()),
        Seed::from(&bump),
    ];
    let signer = Signer::from(&seeds);
    match borsh::from_slice(data).map_err(|_| ProgramError::InvalidInstructionData)? {
        Instruction::Arm {
            expected_revision,
            limits,
        } => {
            let [system, venue_accounts @ ..] = tail else {
                return Err(ProgramError::NotEnoughAccountKeys);
            };
            if system.key() != &SYSTEM || !system.executable() {
                return Err(ProgramError::IncorrectProgramId);
            }
            let venue = Venue::load(trader, venue_accounts)?;
            let mut exposure = venue.exposure()?;
            if &exposure.owner != actor.key() || &exposure.delegate == rule.key() {
                return Err(Rejection::Authority.into());
            }
            let previous = if rule.is_owned_by(&ID) {
                Some(read_policy(rule)?)
            } else {
                None
            };
            let mut policy = Policy::arm(
                previous,
                expected_revision,
                *trader.key(),
                *venue.book.key(),
                exposure,
                limits,
                Clock::get()?.slot,
            )?;
            if previous.is_none() {
                create_policy(actor, rule, &signer)?;
            }
            venue.rotate(actor, rule)?;
            exposure = venue.exposure()?;
            if exposure.delegate != *rule.key() || exposure.owner != policy.owner {
                return Err(Rejection::Delegate.into());
            }
            policy.witness = exposure.witness;
            write_policy(rule, &policy)
        }
        command @ (Instruction::Execute { expected_revision }
        | Instruction::ExecuteApproved {
            expected_revision, ..
        }) => {
            let mut policy = read_policy(rule)?;
            let (venue_accounts, approved_sequence) = match command {
                Instruction::ExecuteApproved {
                    approved_trade_sequence,
                    ..
                } => {
                    let (owner, rest) = tail
                        .split_last()
                        .ok_or(ProgramError::NotEnoughAccountKeys)?;
                    if owner.key() != &policy.owner || !owner.is_signer() {
                        return Err(Rejection::Authority.into());
                    }
                    (rest, Some(approved_trade_sequence))
                }
                _ => (tail, None),
            };
            let venue = Venue::load(trader, venue_accounts)?;
            if policy.trader != *trader.key() || policy.market != *venue.book.key() {
                return Err(Rejection::Unsupported.into());
            }
            let slot = Clock::get()?.slot;
            let before_exposure = venue.exposure()?;
            if let Some(sequence) = approved_sequence {
                if sequence != before_exposure.witness.sol_trade_sequence
                    || sequence < policy.witness.sol_trade_sequence
                {
                    return Err(Rejection::PositionChanged.into());
                }
                policy.witness.sol_trade_sequence = sequence;
            }
            policy.verify_execution(
                expected_revision,
                slot,
                *actor.key(),
                *rule.key(),
                before_exposure,
            )?;
            let before = venue.margin(slot)?;
            let order = policy.order(before)?;
            venue.reduce(rule, signer, order, policy.limits.expiry_slot - 1)?;
            msg!("lossle: native IOC returned");
            let after_exposure = venue.exposure()?;
            if after_exposure.owner != policy.owner || after_exposure.delegate != *rule.key() {
                return Err(Rejection::Delegate.into());
            }
            let receipt =
                policy.settle(slot, before, venue.margin(slot)?, after_exposure.witness)?;
            write_policy(rule, &policy)?;
            let encoded = borsh::to_vec(&receipt).map_err(|_| ProgramError::InvalidAccountData)?;
            cpi::set_return_data(&encoded);
            Ok(())
        }
        Instruction::Disarm { expected_revision } => {
            let [phoenix, log, config, prior] = tail else {
                return Err(ProgramError::NotEnoughAccountKeys);
            };
            let mut policy = read_policy(rule)?;
            let header = trader_header(trader)?;
            if policy.trader != *trader.key() || header.authority() != actor.key() {
                return Err(Rejection::Authority.into());
            }
            let already_revoked = policy.status == Status::Revoked;
            policy.revoke(*actor.key(), expected_revision)?;
            if !already_revoked && header.position_authority() == rule.key() {
                if prior.key() != &policy.previous_delegate {
                    return Err(Rejection::Delegate.into());
                }
                rotate(phoenix, log, config, actor, trader, prior)?;
                if trader_header(trader)?.position_authority() != prior.key() {
                    return Err(Rejection::Delegate.into());
                }
            }
            write_policy(rule, &policy)
        }
    }
}

fn create_policy(actor: &AccountInfo, rule: &AccountInfo, signer: &Signer) -> ProgramResult {
    if !rule.is_owned_by(&SYSTEM) || rule.data_len() != 0 {
        return Err(ProgramError::IllegalOwner);
    }
    let rent = Rent::get()?.minimum_balance(POLICY_SIZE);
    let needed = rent.saturating_sub(rule.lamports());
    if needed != 0 {
        Transfer {
            from: actor,
            to: rule,
            lamports: needed,
        }
        .invoke()?;
    }
    Allocate {
        account: rule,
        space: POLICY_SIZE as u64,
    }
    .invoke_signed(core::slice::from_ref(signer))?;
    Assign {
        account: rule,
        owner: &ID,
    }
    .invoke_signed(core::slice::from_ref(signer))
}

fn read_policy(rule: &AccountInfo) -> Result<Policy, ProgramError> {
    if !rule.is_owned_by(&ID) {
        return Err(ProgramError::IllegalOwner);
    }
    let policy: Policy = borsh::from_slice(&rule.try_borrow_data()?)
        .map_err(|_| ProgramError::InvalidAccountData)?;
    if policy.tag != POLICY_TAG {
        return Err(ProgramError::InvalidAccountData);
    }
    Ok(policy)
}

fn write_policy(rule: &AccountInfo, policy: &Policy) -> ProgramResult {
    let mut data = rule.try_borrow_mut_data()?;
    if data.len() != POLICY_SIZE || !rule.is_owned_by(&ID) {
        return Err(ProgramError::InvalidAccountData);
    }
    policy
        .serialize(&mut &mut data[..])
        .map_err(|_| ProgramError::InvalidAccountData)
}
