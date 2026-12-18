//! Immutable governance inputs. Only the compiled V2 snapshot enters the trade path.
use anchor_lang::prelude::*;
use anchor_lang::solana_program::{
    program::{invoke, invoke_signed},
    system_instruction as system,
};
use atomic_hook_interface::*;
pub const LIFECYCLE: u8 = 17;
pub const TERMS: u8 = 18;
pub const COMPILE: u8 = 19;

#[derive(AnchorSerialize, AnchorDeserialize)]
pub struct Lifecycle {
    pub core: Pubkey,
    pub revision: u64,
    pub before: Vec<Step>,
    pub after: Vec<Step>,
}
#[derive(AnchorSerialize, AnchorDeserialize)]
pub enum Settings {
    Guard(u8, u128),
    Fee([u16; 3], Pubkey, Pubkey, FeeRules),
    Reward([u64; 2], Pubkey, Pubkey, u64, u64),
}
impl Settings {
    pub fn role(&self) -> Role {
        match self {
            Self::Guard(..) => Role::Guard,
            Self::Fee(..) => Role::Fee,
            Self::Reward(..) => Role::Reward,
        }
    }
}
pub type Scope = (Pubkey, Pubkey, u64);
pub fn create(id: &Pubkey, accounts: &[AccountInfo], seeds: &[&[u8]], data: &[u8]) -> R<()> {
    let [state, payer, sys] = accounts else {
        return Err(BAD);
    };
    check(payer.is_signer && state.data_is_empty() && sys.key() == System::id())?;
    let (key, bump) = Pubkey::find_program_address(seeds, id);
    check(key == state.key())?;
    let nonce = [bump];
    let mut signed = seeds.to_vec();
    signed.push(&nonce);
    let needed = Rent::get()?
        .minimum_balance(data.len())
        .saturating_sub(state.lamports());
    if needed > 0 {
        invoke(&system::transfer(payer.key, state.key, needed), accounts)?;
    }
    invoke_signed(
        &system::allocate(state.key, data.len() as u64),
        accounts,
        &[&signed],
    )?;
    invoke_signed(&system::assign(state.key, id), accounts, &[&signed])?;
    state.try_borrow_mut_data()?.copy_from_slice(data);
    Ok(())
}
pub fn configure(id: &Pubkey, accounts: &[AccountInfo], data: &[u8], role: Role) -> R<()> {
    let [_, payer, _] = accounts else {
        return Err(BAD);
    };
    let ((core, market, revision), terms) =
        <(Scope, Settings)>::try_from_slice(&data[1..]).map_err(|_| BAD)?;
    check(
        core != Pubkey::default()
            && market != Pubkey::default()
            && revision != 0
            && terms.role() == role,
    )?;
    match terms {
        Settings::Guard(mask, _) => check(mask < 16)?,
        Settings::Fee(rates, _, _, rules) => check(valid(&rules, &rates))?,
        Settings::Reward(..) => (),
    }
    create(
        id,
        accounts,
        &[
            b"terms",
            core.as_ref(),
            market.as_ref(),
            payer.key.as_ref(),
            &revision.to_le_bytes(),
        ],
        data,
    )
}

fn valid(rules: &FeeRules, rates: &[u16; 3]) -> bool {
    rules.open_bps <= 10000
        && rules.close_bps <= 10000
        && rules
            .splits
            .iter()
            .enumerate()
            .all(|(i, s)| s.iter().map(|&v| u32::from(v)).sum::<u32>() == 10000 && s[2] >= rates[i])
}
