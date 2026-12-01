//! Scoped registry. Clients pin its PDA, including the immutable founding signer.
use super::*;

#[account]
pub struct Registry {
    pub governor: Pubkey,
    pub nominee: Pubkey,
    pub registrar: Pubkey,
    pub risk: Pubkey,
    pub guardian: Pubkey,
    pub finance: Pubkey,
    pub treasury: Pubkey,
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Default)]
pub struct FeeSplit {
    pub vault: u16,
    pub stake: u16,
    pub platform: u16,
}
impl FeeSplit {
    pub fn validate(&self) -> Result<()> {
        require!(u32::from(self.vault) + u32::from(self.stake) + u32::from(self.platform) == 10000, Fault::Terms);
        Ok(())
    }
    pub fn allocate(&self, amount: u64, shares: bool) -> (u64, u64, u64) {
        let cut = |bps| (u128::from(amount) * u128::from(bps) / 10000) as u64;
        let stake = if shares { cut(self.stake) } else { 0 };
        let platform = cut(self.platform);
        (amount - stake - platform, stake, platform)
    }
}
#[account]
pub struct DefaultFeeSplit {
    pub split: FeeSplit,
}
#[derive(Accounts)]
pub struct ConfigureDefaultSplit<'info> {
    #[account(mut)]
    pub signer: Signer<'info>,
    #[account(constraint=registry.governor==signer.key() || registry.risk==signer.key())]
    pub registry: Account<'info, Registry>,
    #[account(init_if_needed,payer=signer,space=std::cmp::max(14, config.to_account_info().data_len()),seeds=[b"fee_split",registry.key().as_ref()],bump)]
    pub config: Account<'info, DefaultFeeSplit>,
    pub system_program: Program<'info, System>,
}

#[account]
pub struct Asset {
    pub collateral: bool,
}
#[account]
pub struct Pair {
    pub current: Pubkey,
}
#[account]
pub struct Membership {
    pub registry: Pubkey,
    pub market: Pubkey,
}

#[derive(Accounts)]
pub struct InitRegistry<'info> {
    #[account(mut)]
    pub founder: Signer<'info>,
    #[account(init,payer=founder,space=8+32*7,seeds=[b"registry",founder.key().as_ref()],bump)]
    pub registry: Account<'info, Registry>,
    pub system_program: Program<'info, System>,
}
#[derive(Accounts)]
pub struct Govern<'info> {
    #[account(mut)]
    pub registry: Account<'info, Registry>,
    pub signer: Signer<'info>,
}
#[derive(Accounts)]
#[instruction(id:Pubkey)]
pub struct RegisterAsset<'info> {
    #[account(mut)]
    pub signer: Signer<'info>,
    #[account(constraint=registry.governor==signer.key() || registry.registrar==signer.key())]
    pub registry: Account<'info, Registry>,
    #[account(init,payer=signer,space=9,seeds=[b"asset",registry.key().as_ref(),id.as_ref()],bump)]
    pub asset: Account<'info, Asset>,
    pub system_program: Program<'info, System>,
}
#[derive(Accounts)]
pub struct SetCollateral<'info> {
    pub signer: Signer<'info>,
    #[account(constraint=registry.governor==signer.key() || registry.registrar==signer.key())]
    pub registry: Account<'info, Registry>,
    pub mint: Account<'info, Mint>,
    #[account(mut,seeds=[b"asset",registry.key().as_ref(),mint.key().as_ref()],bump)]
    pub asset: Account<'info, Asset>,
}
#[derive(Accounts)]
pub struct Activate<'info> {
    #[account(mut)]
    pub governor: Signer<'info>,
    #[account(constraint=registry.governor==governor.key() || registry.registrar==governor.key())]
    pub registry: Account<'info, Registry>,
    pub admin: Signer<'info>,
    #[account(mut,has_one=admin,constraint=!market.managed)]
    pub market: Account<'info, Market>,
    #[account(seeds=[b"asset",registry.key().as_ref(),market.base.as_ref()],bump)]
    pub base: Account<'info, Asset>,
    #[account(seeds=[b"asset",registry.key().as_ref(),market.quote.as_ref()],bump,constraint=quote.collateral)]
    pub quote: Account<'info, Asset>,
    #[account(init_if_needed,payer=governor,space=40,seeds=[b"pair",registry.key().as_ref(),market.base.as_ref(),market.quote.as_ref()],bump)]
    pub pair: Account<'info, Pair>,
    #[account(init,payer=governor,space=72,seeds=[b"membership",market.key().as_ref()],bump)]
    pub membership: Account<'info, Membership>,
    #[account(init_if_needed, payer=governor, space=std::cmp::max(14,maintenance_policy.to_account_info().data_len()), seeds=[b"maintenance", registry.key().as_ref()], bump)]
    pub maintenance_policy: Account<'info, MaintenancePolicy>,
    pub system_program: Program<'info, System>,
}
#[derive(Accounts)]
pub struct ActivateV2<'info> {
    #[account(mut)]
    pub governor: Signer<'info>,
    #[account(constraint=registry.governor==governor.key() || registry.registrar==governor.key())]
    pub registry: Account<'info, Registry>,
    pub admin: Signer<'info>,
    #[account(mut,has_one=admin,constraint=!market.managed)]
    pub market: Account<'info, Market>,
    #[account(seeds=[b"asset",registry.key().as_ref(),market.base.as_ref()],bump)]
    pub base: Account<'info, Asset>,
    #[account(seeds=[b"asset",registry.key().as_ref(),market.quote.as_ref()],bump,constraint=quote.collateral)]
    pub quote: Account<'info, Asset>,
    #[account(init_if_needed,payer=governor,space=40,seeds=[b"pair",registry.key().as_ref(),market.base.as_ref(),market.quote.as_ref()],bump)]
    pub pair: Account<'info, Pair>,
    #[account(init,payer=governor,space=75,seeds=[b"membership",market.key().as_ref()],bump)]
    pub membership: Account<'info, Membership>,
    #[account(mut,seeds=[b"maintenance_v2",registry.key().as_ref()],bump,constraint=policy.active)]
    pub policy: Box<Account<'info,MaintenancePolicyV2>>,
    #[account(init_if_needed,payer=governor,space=MaintenanceBucket::SPACE,seeds=[b"maintenance_bucket",registry.key().as_ref(),&market.terms.max_lev.to_be_bytes()[..1]],bump)]
    pub bucket: Box<Account<'info,MaintenanceBucket>>,
    pub system_program: Program<'info, System>,
}
#[derive(Accounts)]
pub struct ManagedOpen<'info> {
    pub open: Open<'info>,
    #[account(seeds=[b"membership",open.funds.market.key().as_ref()],bump)]
    pub membership: Account<'info, Membership>,
    #[account(seeds=[b"asset",membership.registry.as_ref(),open.funds.market.quote.as_ref()],bump,constraint=quote.collateral)]
    pub quote: Account<'info, Asset>,
    #[account(seeds=[b"pair",membership.registry.as_ref(),open.funds.market.base.as_ref(),open.funds.market.quote.as_ref()],bump,constraint=pair.current==open.funds.market.key())]
    pub pair: Account<'info, Pair>,
}
#[derive(Accounts)]
pub struct Control<'info> {
    pub signer: Signer<'info>,
    pub registry: Account<'info, Registry>,
    #[account(mut)]
    pub market: Account<'info, Market>,
    #[account(has_one=registry,has_one=market)]
    pub membership: Account<'info, Membership>,
}
#[derive(Accounts)]
pub struct ManagedFees<'info> {
    pub funds: Funds<'info>,
    #[account(constraint=registry.finance==funds.actor.key() || registry.governor==funds.actor.key())]
    pub registry: Account<'info, Registry>,
    #[account(has_one=registry,constraint=membership.market==funds.market.key())]
    pub membership: Account<'info, Membership>,
    #[account(mut,token::mint=funds.market.quote,token::authority=registry.treasury)]
    pub receiver: Account<'info, TokenAccount>,
}

#[cfg(test)]
mod fee_split_tests {
    use super::*;

    #[test]
    fn allocated_fees_conserve_quote_and_route_empty_pool_and_dust_to_vault() {
        let split = FeeSplit { vault: 2000, stake: 6000, platform: 2000 };
        assert!(split.validate().is_ok());
        assert_eq!(split.allocate(100, true), (20, 60, 20));
        assert_eq!(split.allocate(100, false), (80, 0, 20));
        assert_eq!(split.allocate(1, true), (1, 0, 0));
        let (vault, stake, platform) = split.allocate(u64::MAX, true);
        assert_eq!(vault + stake + platform, u64::MAX);
        assert!(FeeSplit::default().validate().is_err());
    }
}

pub const PAIRS_PER_PAGE: u64 = 32;

#[account]
pub struct PairDirectory {
    pub count: u64,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy)]
pub struct PairEntry {
    pub base: Pubkey,
    pub quote: Pubkey,
    pub market: Pubkey,
}

#[account]
pub struct PairPage {
    pub entries: Vec<PairEntry>,
}

#[derive(Accounts)]
#[instruction(page_number: u64)]
pub struct RegisterPair<'info> {
    #[account(mut)]
    pub registrar: Signer<'info>,
    #[account(constraint=registry.governor==registrar.key() || registry.registrar==registrar.key())]
    pub registry: Account<'info, Registry>,
    pub market: Account<'info, Market>,
    #[account(seeds=[b"membership",market.key().as_ref()],bump,has_one=registry,has_one=market)]
    pub membership: Account<'info, Membership>,
    #[account(mut,seeds=[b"pair",registry.key().as_ref(),market.base.as_ref(),market.quote.as_ref()],bump,
        constraint=pair.current==market.key(),realloc=41,realloc::payer=registrar,realloc::zero=true)]
    pub pair: Account<'info, Pair>,
    #[account(init_if_needed,payer=registrar,space=16,seeds=[b"pair_directory",registry.key().as_ref()],bump)]
    pub directory: Account<'info, PairDirectory>,
    #[account(init_if_needed,payer=registrar,space=12+96*32,seeds=[b"pair_page",registry.key().as_ref(),&page_number.to_le_bytes()],bump)]
    pub page: Account<'info, PairPage>,
    pub system_program: Program<'info, System>,
}

pub fn append_fixed_pair(ctx: Context<RegisterPair>, page_number: u64) -> Result<()> {
    let a = ctx.accounts;
    let count = a.directory.count;
    require!(page_number == count / PAIRS_PER_PAGE && a.page.entries.len() as u64 == count % PAIRS_PER_PAGE, Fault::Denied);
    let pair = a.pair.to_account_info();
    let mut bytes = pair.try_borrow_mut_data()?;
    require!(bytes[40] == 0, Fault::Denied);
    bytes[40] = 1;
    a.page.entries.push(PairEntry { base: a.market.base, quote: a.market.quote, market: a.market.key() });
    a.directory.count = count.checked_add(1).ok_or(Fault::Terms)?;
    Ok(())
}
