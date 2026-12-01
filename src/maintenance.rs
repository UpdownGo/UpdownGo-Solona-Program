//! Registry-scoped default and the markets whose effective terms follow it.
use super::*;

#[account]
pub struct MaintenancePolicy {
    pub default_bps: u16,
    pub markets: Vec<Pubkey>,
}

#[derive(Accounts)]
pub struct UpdateMaintenance<'info> {
    #[account(mut, constraint = (registry.risk == signer.key() || registry.governor == signer.key()) @ Fault::Denied)]
    pub signer: Signer<'info>,
    pub registry: Account<'info, Registry>,
    #[account(init_if_needed, payer=signer, space=std::cmp::max(14, policy.to_account_info().data_len()), seeds=[b"maintenance",registry.key().as_ref()],bump)]
    pub policy: Account<'info, MaintenancePolicy>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct MarketMaintenance<'info> {
    #[account(mut, constraint = (registry.risk == signer.key() || registry.governor == signer.key()) @ Fault::Denied)]
    pub signer: Signer<'info>,
    pub registry: Account<'info, Registry>,
    #[account(mut)]
    pub market: Account<'info, Market>,
    #[account(has_one=registry, has_one=market)]
    pub membership: Account<'info, Membership>,
    #[account(mut, seeds=[b"maintenance",registry.key().as_ref()],bump)]
    pub policy: Account<'info, MaintenancePolicy>,
    pub system_program: Program<'info, System>,
}

pub fn set_default<'info>(
    ctx: Context<'_, '_, 'info, 'info, UpdateMaintenance<'info>>,
    bps: u16,
) -> Result<()> {
    maintenance_v2::legacy_enabled(&ctx.accounts.registry)?;
    let policy = &mut ctx.accounts.policy;
    require!(
        bps < 10000 && ctx.remaining_accounts.len() == policy.markets.len(),
        Fault::Terms
    );
    for (key, info) in policy.markets.iter().zip(ctx.remaining_accounts) {
        require_keys_eq!(*key, info.key(), Fault::Denied);
        let mut market = Account::<Market>::try_from(info)?;
        market.terms.maintenance = bps;
        require!(market.terms.valid(), Fault::Terms);
        market.exit(ctx.program_id)?;
        emit_config(&market);
    }
    policy.default_bps = bps;
    Ok(())
}

pub fn set_market(
    ctx: Context<MarketMaintenance>,
    daily: u16,
    reward: u16,
    max_leverage: u16,
    override_bps: Option<u16>,
) -> Result<()> {
    let a = ctx.accounts;
    maintenance_v2::legacy_enabled(&a.registry)?;
    let policy = &mut a.policy;
    let market = &mut a.market;
    market.terms.daily = daily;
    market.terms.reward = reward;
    market.terms.max_lev = max_leverage;
    market.terms.maintenance = override_bps.unwrap_or(policy.default_bps);
    require!(market.terms.valid(), Fault::Terms);
    let index = policy.markets.iter().position(|key| *key == market.key());
    match (index, override_bps) {
        (None, None) => {
            enroll(policy, market.key(), &a.signer, &a.system_program)?;
        }
        (Some(i), Some(_)) => {
            policy.markets.swap_remove(i);
        }
        _ => {}
    }
    emit_config(market);
    Ok(())
}

pub fn enroll<'info>(
    policy: &mut Account<'info, MaintenancePolicy>,
    market: Pubkey,
    payer: &Signer<'info>,
    system: &Program<'info, System>,
) -> Result<()> {
    let info = policy.to_account_info();
    let size = 14 + 32 * (policy.markets.len() + 1);
    if info.data_len() < size {
        let rent = Rent::get()?
            .minimum_balance(size)
            .saturating_sub(info.lamports());
        if rent > 0 {
            anchor_lang::system_program::transfer(
                CpiContext::new(
                    system.to_account_info(),
                    anchor_lang::system_program::Transfer {
                        from: payer.to_account_info(),
                        to: info.clone(),
                    },
                ),
                rent,
            )?;
        }
        info.resize(size)?;
    }
    policy.markets.push(market);
    Ok(())
}
