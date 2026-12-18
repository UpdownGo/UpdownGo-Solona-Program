//! V1 Borsh ABI and shared account checks. No on-chain entrypoint.
pub mod v2;
use anchor_lang::prelude::*;
use anchor_lang::solana_program::program_error::ProgramError;
use anchor_spl::token::{self, TokenAccount, Transfer};
#[derive(AnchorSerialize, AnchorDeserialize, PartialEq, Debug, Clone, Copy)]
pub enum Role {
    Guard,
    Fee,
    Reward,
    Extension,
}
#[derive(AnchorSerialize, AnchorDeserialize, PartialEq, Debug, Clone, Copy)]
pub enum Policy {
    Required,
    Optional,
    Guard,
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct Step {
    pub program: Pubkey,
    pub role: Role,
    pub policy: Policy,
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct FeeRules {
    pub open_bps: u16,
    pub close_bps: u16,
    pub splits: [[u16; 3]; 3],
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct Plan {
    pub market: Pubkey,
    pub revision: u64,
    pub before: Vec<Step>,
    pub after: Vec<Step>,
    pub earn_bps: [u16; 3],
    pub max_added: u128,
    pub reward_rates: [u64; 2],
    pub earn_program: Pubkey,
    pub earn_state: Pubkey,
    pub pool_program: Pubkey,
    pub pool_state: Pubkey,
    pub sync: Option<FeeRules>,
}
fn validate(before: &[Role], after: &[Role]) -> bool {
    use Role::*;
    let mut fee = false;
    for r in before {
        match r {
            Guard if fee => return false,
            Reward => return false,
            Fee if fee => return false,
            Fee => fee = true,
            _ => (),
        }
    }
    if !fee {
        return false;
    }
    fee = false;
    let mut reward = false;
    for r in after {
        match r {
            Guard => return false,
            Fee if fee => return false,
            Fee => fee = true,
            Reward if !fee || reward => return false,
            Reward => reward = true,
            _ => (),
        }
    }
    fee
}
impl Plan {
    pub fn valid(&self) -> bool {
        let roles = |s: &[Step]| s.iter().map(|x| x.role).collect::<Vec<_>>();
        if self.revision == 0
            || self.earn_bps.iter().any(|x| *x > 10000)
            || !validate(&roles(&self.before), &roles(&self.after))
        {
            return false;
        }
        if let Some(r) = &self.sync {
            if r.open_bps > 10000
                || r.close_bps > 10000
                || r.splits.iter().enumerate().any(|(i, s)| {
                    s.iter().map(|&v| u32::from(v)).sum::<u32>() != 10000 || s[2] < self.earn_bps[i]
                })
            {
                return false;
            }
        }
        let mut fee = None;
        for q in [&self.before, &self.after] {
            if q.len() > 8 {
                return false;
            }
            for (i, s) in q.iter().enumerate() {
                if s.program == Pubkey::default() || q[..i].iter().any(|x| x.program == s.program) {
                    return false;
                }
                match (s.role, s.policy) {
                    (Role::Fee, Policy::Required) => {
                        if fee.is_some() && fee != Some(s.program) {
                            return false;
                        }
                        fee = Some(s.program)
                    }
                    (Role::Guard, Policy::Guard)
                    | (Role::Reward, Policy::Optional)
                    | (Role::Extension, Policy::Required | Policy::Optional) => (),
                    _ => return false,
                }
            }
        }
        true
    }
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Default)]
pub struct Trade {
    pub owner: Pubkey,
    pub added: u128,
    pub reduced: u128,
    pub volume: u128,
    pub loss: u64,
    pub fees: [u64; 3],
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct Asset {
    pub mint: Pubkey,
    pub vault: Pubkey,
    pub index: u128,
    pub reserve: u64,
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct Pool {
    pub manager: Pubkey,
    pub core_authority: Pubkey,
    pub principal: Pubkey,
    pub total: u64,
    pub assets: Vec<Asset>,
}
#[derive(AnchorSerialize, AnchorDeserialize, Default)]
pub struct Position {
    pub owner: Pubkey,
    pub pool: Pubkey,
    pub shares: u64,
    pub index: [u128; 8],
    pub owed: [u64; 8],
}
#[derive(AnchorSerialize, AnchorDeserialize)]
pub enum Command {
    Publish(Plan),
    Run(Role, bool, Trade),
    Init(Pool),
    Pay(u64, Pubkey),
    Notify(u8, u64),
    Stake(u64),
    Exit(u64),
    Claim(u8),
    TopUp(u8, u64),
    Fund(u64),
    PublishV2(Plan, v2::Rules),
    RunV2(Role, v2::ContextV2),
    InitStats(Pubkey, Pubkey, Pubkey),
    Record(v2::ContextV2, u64),
    // Appended discriminator 14. Existing commands and legacy Pool bytes stay unchanged.
    InitPlatform(Pool),
    // 15: unsigned, read-only receiver discovery. 16: final retirement of a drained legacy pool.
    QuoteCredit(Pubkey, u64),
    RetireLegacy,
}

/// Fixed Borsh return contract for QuoteCredit. Notify consumes the opaque route.
#[derive(AnchorSerialize, AnchorDeserialize, Default)]
pub struct CreditRoute {
    pub reason: u8,
    pub destination: Pubkey,
    pub route: u8,
    pub minimum_balance: u64,
}
pub type R<T> = std::result::Result<T, ProgramError>;
pub const BAD: ProgramError = ProgramError::InvalidAccountData;
// In this layout core_authority stores the trusted TradeCore program, not a market PDA.
pub const PLATFORM_EARN: u8 = 4;
pub const UNIT: u128 = 1_000_000_000_000_000_000;
pub fn check(ok: bool) -> R<()> {
    if ok {
        Ok(())
    } else {
        Err(BAD)
    }
}
pub fn read<T: AnchorDeserialize>(a: &AccountInfo, tag: u8) -> R<T> {
    let bytes = a.try_borrow_data()?;
    check(bytes.first() == Some(&tag))?;
    T::deserialize(&mut &bytes[1..]).map_err(|_| BAD)
}
pub fn write<T: AnchorSerialize>(a: &AccountInfo, tag: u8, value: &T) -> R<()> {
    let mut bytes = a.try_borrow_mut_data()?;
    check(!bytes.is_empty())?;
    bytes[0] = tag;
    value.serialize(&mut &mut bytes[1..]).map_err(|_| BAD)
}
pub fn wallet(a: &AccountInfo) -> R<TokenAccount> {
    check(a.owner == &token::ID)?;
    TokenAccount::try_deserialize(&mut &a.try_borrow_data()?[..]).map_err(|_| BAD)
}

pub fn bps(value: u128, rate: u64) -> R<u64> {
    (value.checked_mul(rate.into()).ok_or(BAD)? / 10000)
        .try_into()
        .map_err(|_| BAD)
}
// Receiver quote and commit must use identical checked arithmetic.
impl Pool {
    pub fn can_credit(&self, i: usize, n: u64) -> bool {
        self.next_credit(i, n).is_ok()
    }
    pub fn next_credit(&self, i: usize, amount: u64) -> R<(u128, u64)> {
        check(self.total > 0 && amount > 0)?;
        let asset = self.assets.get(i).ok_or(BAD)?;
        let delta = u128::from(amount) * UNIT / u128::from(self.total);
        check(delta > 0)?;
        Ok((
            asset.index.checked_add(delta).ok_or(BAD)?,
            asset.reserve.checked_add(amount).ok_or(BAD)?,
        ))
    }
}
pub fn transfer<'a>(
    state: &AccountInfo<'a>,
    actor: &AccountInfo<'a>,
    rest: &[AccountInfo<'a>],
    bump: u8,
    inbound: bool,
    amount: u64,
) -> R<()> {
    let [vault, user, signer, program, ..] = rest else {
        return Err(BAD);
    };
    check(amount > 0)?;
    let seeds: &[&[u8]] = &[b"vault", state.key.as_ref(), &[bump]];
    let (from, to, auth) = if inbound {
        (user, vault, actor)
    } else {
        (vault, user, signer)
    };
    token::transfer(
        CpiContext::new_with_signer(
            program.clone(),
            Transfer {
                from: from.clone(),
                to: to.clone(),
                authority: auth.clone(),
            },
            &[seeds],
        ),
        amount,
    )
    .map_err(ProgramError::from)?;
    Ok(())
}
#[test]
fn reject_bad_dependency_order() {
    use Role::*;
    assert!(validate(&[Guard, Fee], &[Fee, Reward]));
    assert!(!validate(&[Fee, Guard], &[Fee, Reward]));
    assert!(!validate(&[Fee], &[Reward, Fee]));
}
