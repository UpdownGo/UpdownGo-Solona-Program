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

#[cfg(test)]
mod synthetic_tests {
    use super::*;
    #[test]
    fn symbol_must_identify_the_registered_asset() {
        let id = Pubkey::new_from_array(anchor_lang::solana_program::hash::hash(b"AtomicTrade:asset:BTC").to_bytes());
        assert!(valid_symbol(id, "BTC"));
        assert!(!valid_symbol(id, "ETH"));
        assert!(!valid_symbol(id, "btc"));
    }
}
fn valid_symbol(id: Pubkey, symbol: &str) -> bool {
    let bytes = symbol.as_bytes();
    (2..=12).contains(&bytes.len()) && bytes[0].is_ascii_uppercase()
        && bytes.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && anchor_lang::solana_program::hash::hashv(&[b"AtomicTrade:asset:", bytes]).to_bytes() == id.to_bytes()
}

#[account]
pub struct SyntheticMetadata {
    pub symbol: String,
}

#[derive(Accounts)]
#[instruction(id: Pubkey)]
pub struct RegisterSynthetic<'info> {
    #[account(mut)]
    pub signer: Signer<'info>,
    #[account(constraint=registry.governor==signer.key() || registry.registrar==signer.key())]
    pub registry: Account<'info, Registry>,
    #[account(seeds=[b"asset",registry.key().as_ref(),id.as_ref()],bump)]
    pub asset: Account<'info, Asset>,
    #[account(init_if_needed,payer=signer,space=24,seeds=[b"synthetic",registry.key().as_ref(),id.as_ref()],bump)]
    pub metadata: Account<'info, SyntheticMetadata>,
    pub system_program: Program<'info, System>,
}

pub fn register_symbol(ctx: Context<RegisterSynthetic>, id: Pubkey, symbol: String) -> Result<()> {
    require!(valid_symbol(id, &symbol), Fault::Terms);
    require!(ctx.accounts.metadata.symbol.is_empty() || ctx.accounts.metadata.symbol == symbol, Fault::Terms);
    ctx.accounts.metadata.symbol = symbol;
    Ok(())
}

#[account]
#[derive(InitSpace)]
pub struct RegistryPricing {
    pub registry: Pubkey,
    pub price_program: Pubkey,
}

#[derive(Accounts)]
pub struct ConfigurePricing<'info> {
    #[account(mut)]
    pub governor: Signer<'info>,
    #[account(has_one = governor)]
    pub registry: Account<'info, Registry>,
    #[account(init_if_needed, payer = governor, space = 8 + RegistryPricing::INIT_SPACE,
        seeds = [b"registry-pricing", registry.key().as_ref()], bump)]
    pub pricing: Account<'info, RegistryPricing>,
    /// CHECK: Governance selects the executable used for read-only pricing calls.
    #[account(executable, constraint = price_program.key() != crate::ID @ Fault::Terms)]
    pub price_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[event]
pub struct RegistryPriceProgramChangedV1 {
    pub registry: Pubkey,
    pub previous: Pubkey,
    pub current: Pubkey,
}

#[derive(Accounts)]
pub struct PreviewExternalMark<'info> {
    pub market: Account<'info, Market>,
    #[account(seeds = [b"membership", market.key().as_ref()], bump, has_one = market)]
    pub membership: Account<'info, Membership>,
    #[account(seeds = [b"registry-pricing", membership.registry.as_ref()], bump,
        constraint = pricing.registry == membership.registry @ Fault::Price)]
    pub pricing: Account<'info, RegistryPricing>,
    /// CHECK: Address and executable status bind this call to the governed price program.
    #[account(address = pricing.price_program, executable)]
    pub price_program: UncheckedAccount<'info>,
    /// CHECK: Canonical strategy PDA, interpreted by the verified price program.
    #[account(seeds = [b"policy", crate::ID.as_ref(), market.key().as_ref()], bump,
        seeds::program = price_program.key(), owner = price_program.key())]
    pub policy: UncheckedAccount<'info>,
}

pub fn external_mark<'info>(
    accounts: &PreviewExternalMark<'info>,
    feeds: &[AccountInfo<'info>],
) -> Result<u128> {
    invoke_mark(&accounts.market.to_account_info(), &accounts.policy.to_account_info(),
        &accounts.price_program.to_account_info(), feeds, Clock::get()?.unix_timestamp)
}

pub fn invoke_mark<'info>(
    market: &AccountInfo<'info>,
    policy: &AccountInfo<'info>,
    program: &AccountInfo<'info>,
    feeds: &[AccountInfo<'info>],
    now: i64,
) -> Result<u128> {
    use anchor_lang::solana_program::{
        instruction::{AccountMeta, Instruction},
        program::{get_return_data, invoke},
    };
    let program_id = program.key();
    let mut infos = vec![market.clone(), policy.clone()];
    infos.extend_from_slice(feeds);
    let instruction = Instruction {
        program_id,
        accounts: infos.iter().map(|a| AccountMeta::new_readonly(a.key(), false)).collect(),
        // Anchor discriminator for global:read_mark_v1.
        data: [50, 86, 85, 41, 247, 156, 206, 215].to_vec(),
    };
    infos.push(program.clone());
    invoke(&instruction, &infos)?;
    let (producer, data) = get_return_data().ok_or(Fault::Price)?;
    require_keys_eq!(producer, program_id, Fault::Price);
    let mark = atomic_trade_price_interface::Mark::decode(
        &data, market.key().to_bytes(), now,
    ).ok_or(Fault::Price)?;
    Ok(mark.price18)
}

pub fn resolve_mark_price_accounts<'info>(
    a: &PreviewExternalMark<'info>,
    discovery: &[AccountInfo<'info>],
) -> Result<()> {
    use anchor_lang::solana_program::{
        instruction::{AccountMeta, Instruction},
        program::{get_return_data, invoke, set_return_data},
    };
    let market = a.market.key();
    require!(prices::routing_registry(&a.market.to_account_info().try_borrow_data()?)?
        == Some(a.membership.registry), Fault::Price);
    let [source] = discovery else { return err!(Fault::Price); };
    let program = a.price_program.key();
    let expected = Pubkey::find_program_address(&[b"source", market.as_ref()], &program).0;
    require_keys_eq!(source.key(), expected, Fault::Price);
    let infos = [a.market.to_account_info(), a.policy.to_account_info(), source.clone(), a.price_program.to_account_info()];
    let instruction = Instruction {
        program_id: program,
        accounts: infos[..3].iter().map(|i| AccountMeta::new_readonly(i.key(), false)).collect(),
        data: [46, 126, 117, 176, 160, 161, 19, 27].to_vec(),
    };
    invoke(&instruction, &infos)?;
    let (producer, bytes) = get_return_data().ok_or(Fault::Price)?;
    require_keys_eq!(producer, program, Fault::Price);
    let mut list = atomic_trade_price_interface::MarkPriceAccounts::decode_feeds(&bytes, market.to_bytes()).ok_or(Fault::Price)?;
    let mut addresses = vec![a.pricing.key().to_bytes(), program.to_bytes(), market.to_bytes(), a.policy.key().to_bytes()];
    addresses.append(&mut list.addresses);
    list.addresses = addresses;
    set_return_data(&list.encode().ok_or(Fault::Price)?);
    Ok(())
}
