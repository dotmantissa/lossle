use borsh::{BorshDeserialize, BorshSerialize};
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
    Exposure, Key, Limits, Margin, POLICY_SIZE, Policy, Rejection, Status, Witness,
};

pub const ID: Key = [
    0x3e, 0x51, 0xef, 0xcb, 0xe0, 0xef, 0x59, 0x9a, 0xa3, 0x76, 0x7c, 0x22, 0xd9, 0xd5, 0x36, 0xc8,
    0xcf, 0xaa, 0x4c, 0xbe, 0xd8, 0xfd, 0x10, 0x50, 0xf1, 0x4b, 0xd1, 0x7b, 0x8f, 0x58, 0xd2, 0x5a,
];
const TAG: [u8; 8] = *b"LOSSLAB1";
const SEED: &[u8] = b"lossle-sandbox-v1";
const SIZE: usize = 73 + POLICY_SIZE;
const OPEN_LOTS: u64 = 7000;
const CLEAN_DEPTH: u64 = 4000;
const THIN_DEPTH: u64 = 3000;
const BID_TICKS: u64 = 149_500;

entrypoint!(process_instruction);

#[derive(BorshDeserialize)]
enum Command {
    Initialize {
        nonce: u64,
    },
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
    Thin {
        expected_revision: u64,
    },
}

#[derive(BorshDeserialize, BorshSerialize)]
struct Fixture {
    tag: [u8; 8],
    owner: Key,
    nonce: u64,
    depth: u64,
    lots: u64,
    sequence: u64,
    policy: Option<Policy>,
}

impl Fixture {
    fn read(account: &AccountInfo) -> Result<Self, ProgramError> {
        if !account.is_owned_by(&ID) || account.data_len() != SIZE {
            return Err(ProgramError::InvalidAccountData);
        }
        let bytes = account.try_borrow_data()?;
        let mut remaining = &bytes[..];
        let fixture =
            Self::deserialize(&mut remaining).map_err(|_| ProgramError::InvalidAccountData)?;
        if fixture.tag != TAG || remaining.iter().any(|byte| *byte != 0) {
            return Err(ProgramError::InvalidAccountData);
        }
        Ok(fixture)
    }

    fn write(&self, account: &AccountInfo) -> ProgramResult {
        let mut bytes = account.try_borrow_mut_data()?;
        bytes.fill(0);
        self.serialize(&mut &mut bytes[..])
            .map_err(|_| ProgramError::InvalidAccountData)
    }

    fn exposure(&self, address: Key) -> Exposure {
        let delegate = if self
            .policy
            .is_some_and(|policy| policy.status != Status::Revoked)
        {
            address
        } else {
            self.owner
        };
        Exposure {
            owner: self.owner,
            delegate,
            witness: Witness {
                trader_sequence: 1,
                selected_generation: 1,
                other_generation: 1,
                selected_lots: self.lots,
                other_lots: 100,
                sol_trade_sequence: self.sequence,
            },
        }
    }

    fn margin(&self) -> Result<Margin, ProgramError> {
        let sold = OPEN_LOTS
            .checked_sub(self.lots)
            .ok_or(Rejection::Arithmetic)?;
        Ok(Margin {
            equity: 305_955_750 - (sold * 2093 / 4) as i64,
            maintenance: 268_325_000 - sold * 37_375,
            native_liquidatable: false,
        })
    }
}

impl From<Rejection> for ProgramError {
    fn from(value: Rejection) -> Self {
        Self::Custom(value as u32)
    }
}

fn address(owner: &Key, nonce: &[u8; 8]) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[SEED, owner, nonce], &Pubkey::new_from_array(ID))
}

pub fn process_instruction(program: &Key, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    if program != &ID {
        return Err(ProgramError::IncorrectProgramId);
    }
    let [actor, account, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !actor.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if !account.is_writable() {
        return Err(ProgramError::InvalidAccountData);
    }
    let command = borsh::from_slice(data).map_err(|_| ProgramError::InvalidInstructionData)?;
    if let Command::Initialize { nonce } = command {
        let [system] = rest else {
            return Err(ProgramError::NotEnoughAccountKeys);
        };
        if system.key() != &SYSTEM || !system.executable() {
            return Err(ProgramError::IncorrectProgramId);
        }
        return initialize(actor, account, nonce);
    }
    if !rest.is_empty() {
        return Err(ProgramError::InvalidInstructionData);
    }
    let mut fixture = Fixture::read(account)?;
    if address(&fixture.owner, &fixture.nonce.to_le_bytes())
        .0
        .as_array()
        != account.key()
    {
        return Err(ProgramError::InvalidSeeds);
    }
    if !matches!(command, Command::Execute { .. }) && actor.key() != &fixture.owner {
        return Err(Rejection::Authority.into());
    }
    let slot = Clock::get()?.slot;
    match command {
        Command::Initialize { .. } => return Err(ProgramError::InvalidInstructionData),
        Command::Arm {
            expected_revision,
            limits,
        } => {
            fixture.policy = Some(Policy::arm(
                fixture.policy,
                expected_revision,
                *account.key(),
                *account.key(),
                fixture.exposure(*account.key()),
                limits,
                slot,
            )?);
        }
        Command::Execute { expected_revision } => {
            let mut policy = fixture.policy.ok_or(Rejection::Inactive)?;
            policy.verify_execution(
                expected_revision,
                slot,
                *actor.key(),
                *account.key(),
                fixture.exposure(*account.key()),
            )?;
            let before = fixture.margin()?;
            let order = policy.order(before)?;
            let fill = if order.floor_ticks <= BID_TICKS {
                order.cap_lots.min(fixture.depth)
            } else {
                0
            };
            if fill < order.min_lots {
                return Err(Rejection::TooSmall.into());
            }
            fixture.lots -= fill;
            fixture.depth -= fill;
            fixture.sequence = fixture
                .sequence
                .checked_add(1)
                .ok_or(Rejection::Arithmetic)?;
            fixture.write(account)?;
            msg!("lossle sandbox: synthetic fill before settlement");
            let receipt = policy.settle(
                slot,
                before,
                fixture.margin()?,
                fixture.exposure(*account.key()).witness,
            )?;
            fixture.policy = Some(policy);
            cpi::set_return_data(
                &borsh::to_vec(&receipt).map_err(|_| ProgramError::InvalidAccountData)?,
            );
        }
        Command::Disarm { expected_revision } => {
            fixture
                .policy
                .as_mut()
                .ok_or(Rejection::Inactive)?
                .revoke(*actor.key(), expected_revision)?;
        }
        Command::Thin { expected_revision } => {
            let policy = fixture.policy.ok_or(Rejection::Inactive)?;
            policy.check_revision(expected_revision)?;
            if policy.status != Status::Armed
                || slot >= policy.limits.expiry_slot
                || fixture.depth <= THIN_DEPTH
            {
                return Err(Rejection::Inactive.into());
            }
            fixture.depth = THIN_DEPTH;
            fixture.sequence = fixture
                .sequence
                .checked_add(1)
                .ok_or(Rejection::Arithmetic)?;
        }
    }
    fixture.write(account)
}

fn initialize(actor: &AccountInfo, account: &AccountInfo, nonce: u64) -> ProgramResult {
    let nonce_bytes = nonce.to_le_bytes();
    let (canonical, bump) = address(actor.key(), &nonce_bytes);
    if account.key() != canonical.as_array() {
        return Err(ProgramError::InvalidSeeds);
    }
    if !account.is_owned_by(&SYSTEM) || account.data_len() != 0 {
        return Err(ProgramError::AccountAlreadyInitialized);
    }
    let bump = [bump];
    let seeds = [
        Seed::from(SEED),
        Seed::from(actor.key()),
        Seed::from(&nonce_bytes),
        Seed::from(&bump),
    ];
    let signer = [Signer::from(&seeds)];
    let needed = Rent::get()?
        .minimum_balance(SIZE)
        .saturating_sub(account.lamports());
    if needed != 0 {
        Transfer {
            from: actor,
            to: account,
            lamports: needed,
        }
        .invoke()?;
    }
    Allocate {
        account,
        space: SIZE as u64,
    }
    .invoke_signed(&signer)?;
    Assign {
        account,
        owner: &ID,
    }
    .invoke_signed(&signer)?;
    Fixture {
        tag: TAG,
        owner: *actor.key(),
        nonce,
        depth: CLEAN_DEPTH,
        lots: OPEN_LOTS,
        sequence: 0,
        policy: None,
    }
    .write(account)
}
