//! Registry maintenance defaults and a bounded index of inheriting leverage limits.
use super::*;

#[account]
pub struct MaintenancePolicyV2 {
    pub default_bps: u16,
    pub highest_leverage: u16,
    pub active: bool,
    pub occupied_groups: [u64; 4],
    pub group_max: [u16; 256],
}
impl MaintenancePolicyV2 {
    pub const SPACE: usize = 8 + 2 + 2 + 1 + 32 + 512;

    fn validate_default(&self, bps: u16) -> Result<()> {
        require!(
            bps < 10000 && u32::from(bps) * u32::from(self.highest_leverage) < 10000,
            Fault::Terms
        );
        Ok(())
    }

    fn record_bucket(&mut self, group: u8, bucket: &MaintenanceBucket) {
        let highest = highest_bit(&bucket.occupied);
        self.group_max[usize::from(group)] =
            highest.map_or(0, |low| u16::from_be_bytes([group, low]));
        set_bit(&mut self.occupied_groups, group, highest.is_some());
        self.highest_leverage =
            highest_bit(&self.occupied_groups).map_or(0, |high| self.group_max[usize::from(high)]);
    }
}

#[account]
pub struct MaintenanceBucket {
    pub counts: [u32; 256],
    pub occupied: [u64; 4],
}

impl MaintenanceBucket {
    pub const SPACE: usize = 8 + 1024 + 32;

    fn change(&mut self, policy: &mut MaintenancePolicyV2, leverage: u16, add: bool) -> Result<()> {
        let [group, low] = leverage.to_be_bytes();
        let count = &mut self.counts[usize::from(low)];
        *count = if add {
            count.checked_add(1)
        } else {
            count.checked_sub(1)
        }
        .ok_or(Fault::Terms)?;
        set_bit(&mut self.occupied, low, *count != 0);
        policy.record_bucket(group, self);
        Ok(())
    }
}

fn set_bit(bits: &mut [u64; 4], index: u8, value: bool) {
    let mask = 1u64 << (index % 64);
    let word = &mut bits[usize::from(index / 64)];
    if value {
        *word |= mask;
    } else {
        *word &= !mask;
    }
}

fn highest_bit(bits: &[u64; 4]) -> Option<u8> {
    bits.iter().enumerate().rev().find_map(|(index, word)| {
        (*word != 0).then(|| (64 * index + 63 - word.leading_zeros() as usize) as u8)
    })
}

#[event]
pub struct MaintenanceDefaultChangedV2 {
    pub registry: Pubkey,
    pub default_bps: u16,
}

#[derive(Accounts)]
pub struct UpdateMaintenanceV2<'info> {
    pub signer: Signer<'info>,
    #[account(constraint = registry.risk == signer.key() || registry.governor == signer.key() @ Fault::Denied)]
    pub registry: Account<'info, Registry>,
    #[account(mut, seeds=[b"maintenance_v2", registry.key().as_ref()], bump, constraint=policy.active @ Fault::Denied,
        constraint=policy.to_account_info().data_len()==MaintenancePolicyV2::SPACE @ Fault::Terms)]
    pub policy: Box<Account<'info, MaintenancePolicyV2>>,
}

pub fn update_default(ctx: Context<UpdateMaintenanceV2>, bps: u16) -> Result<()> {
    let policy = &mut ctx.accounts.policy;
    policy.validate_default(bps)?;
    policy.default_bps = bps;
    emit!(MaintenanceDefaultChangedV2 {
        registry: ctx.accounts.registry.key(),
        default_bps: bps
    });
    Ok(())
}

const REGISTRY_BASE: usize = 8 + 32 * 7;
const MEMBER_BASE: usize = 72;
const MEMBER_V2: usize = MEMBER_BASE + 3;

pub fn legacy_enabled(registry: &Account<Registry>) -> Result<()> {
    let info = registry.to_account_info();
    let data = info.try_borrow_data()?;
    require!(
        data.len() == REGISTRY_BASE
            || (data.len() == REGISTRY_BASE + 1 && data[REGISTRY_BASE] == 0),
        Fault::Denied
    );
    Ok(())
}

fn validate_market_layout(market: &Account<Market>) -> Result<()> {
    let info = market.to_account_info();
    let data = info.try_borrow_data()?;
    require!(
        data.len() == MARKET_BASE || data.len() == MARKET_BASE + ITEM_BYTES,
        Fault::Terms
    );
    ItemSplits::read(&data, MARKET_BASE)?;
    Ok(())
}

fn write_override(member: &Account<Membership>, value: Option<u16>) -> Result<()> {
    let info = member.to_account_info();
    let mut data = info.try_borrow_mut_data()?;
    require!(data.len() == MEMBER_V2, Fault::Terms);
    data[MEMBER_BASE] = u8::from(value.is_some());
    data[MEMBER_BASE + 1..].copy_from_slice(&value.unwrap_or_default().to_le_bytes());
    Ok(())
}

fn read_override(member: &Account<Membership>) -> Result<Option<u16>> {
    let info = member.to_account_info();
    let data = info.try_borrow_data()?;
    require!(data.len() == MEMBER_V2, Fault::Terms);
    let bps = u16::from_le_bytes([data[73], data[74]]);
    match data[72] {
        0 if bps == 0 => Ok(None),
        1 => Ok(Some(bps)),
        _ => err!(Fault::Terms),
    }
}

#[account]
pub struct MaintenanceMigration {
    pub expected: u32,
    pub migrated: u32,
    pub followers: u32,
}

#[derive(Accounts)]
pub struct BeginMaintenanceMigration<'info> {
    #[account(mut)]
    pub governor: Signer<'info>,
    #[account(mut, has_one=governor)]
    pub registry: Account<'info, Registry>,
    #[account(init_if_needed,payer=governor,space=std::cmp::max(14,legacy.to_account_info().data_len()),seeds=[b"maintenance",registry.key().as_ref()],bump)]
    pub legacy: Account<'info, MaintenancePolicy>,
    #[account(init,payer=governor,space=MaintenancePolicyV2::SPACE,seeds=[b"maintenance_v2",registry.key().as_ref()],bump)]
    pub policy: Box<Account<'info, MaintenancePolicyV2>>,
    #[account(init,payer=governor,space=20,seeds=[b"maintenance_migration",registry.key().as_ref()],bump)]
    pub migration: Account<'info, MaintenanceMigration>,
    pub system_program: Program<'info, System>,
}

fn grow_account<'info>(
    account: &AccountInfo<'info>,
    size: usize,
    payer: &Signer<'info>,
    system: &Program<'info, System>,
) -> Result<()> {
    let rent = Rent::get()?
        .minimum_balance(size)
        .saturating_sub(account.lamports());
    if rent > 0 {
        anchor_lang::system_program::transfer(
            CpiContext::new(
                system.to_account_info(),
                anchor_lang::system_program::Transfer {
                    from: payer.to_account_info(),
                    to: account.clone(),
                },
            ),
            rent,
        )?;
    }
    account.resize(size)?;
    Ok(())
}

pub fn begin(ctx: Context<BeginMaintenanceMigration>, expected: u32) -> Result<()> {
    let a = ctx.accounts;
    legacy_enabled(&a.registry)?;
    require!(expected as usize >= a.legacy.markets.len(), Fault::Terms);
    if a.legacy.to_account_info().try_borrow_data()?[..8] == [0; 8] {
        a.legacy.default_bps = 200;
    }
    a.policy.validate_default(a.legacy.default_bps)?;
    a.policy.default_bps = a.legacy.default_bps;
    a.migration.expected = expected;
    let registry = a.registry.to_account_info();
    if registry.data_len() == REGISTRY_BASE {
        grow_account(&registry, REGISTRY_BASE + 1, &a.governor, &a.system_program)?;
    }
    registry.try_borrow_mut_data()?[REGISTRY_BASE] = 1;
    Ok(())
}

#[derive(Accounts)]
pub struct MigrateMaintenanceMarket<'info> {
    #[account(mut)]
    pub governor: Signer<'info>,
    #[account(has_one=governor)]
    pub registry: Account<'info, Registry>,
    #[account(constraint=market.managed)]
    pub market: Account<'info, Market>,
    #[account(mut,has_one=registry,has_one=market,seeds=[b"membership",market.key().as_ref()],bump)]
    pub membership: Account<'info, Membership>,
    #[account(seeds=[b"maintenance",registry.key().as_ref()],bump)]
    pub legacy: Account<'info, MaintenancePolicy>,
    #[account(mut,seeds=[b"maintenance_v2",registry.key().as_ref()],bump,constraint=!policy.active)]
    pub policy: Box<Account<'info, MaintenancePolicyV2>>,
    #[account(mut,seeds=[b"maintenance_migration",registry.key().as_ref()],bump)]
    pub migration: Account<'info, MaintenanceMigration>,
    #[account(init_if_needed,payer=governor,space=MaintenanceBucket::SPACE,seeds=[b"maintenance_bucket",registry.key().as_ref(),&market.terms.max_lev.to_be_bytes()[..1]],bump)]
    pub bucket: Box<Account<'info, MaintenanceBucket>>,
    pub system_program: Program<'info, System>,
}

pub fn migrate_market(ctx: Context<MigrateMaintenanceMarket>, rollback: bool) -> Result<()> {
    let a = ctx.accounts;
    let info = a.membership.to_account_info();
    validate_market_layout(&a.market)?;
    let size = info.data_len();
    require!(size == MEMBER_BASE || size == MEMBER_V2, Fault::Terms);
    let follows = a.legacy.markets.contains(&a.market.key());
    let value = (!follows).then_some(a.market.terms.maintenance);
    require!(
        a.market.terms.valid() && (!follows || a.market.terms.maintenance == a.policy.default_bps),
        Fault::Terms
    );
    if size == MEMBER_V2 {
        require!(read_override(&a.membership)? == value, Fault::Terms);
    }
    if (rollback && size == MEMBER_BASE) || (!rollback && size == MEMBER_V2) {
        return Ok(());
    }
    if rollback {
        info.resize(MEMBER_BASE)?;
        a.migration.migrated = a.migration.migrated.checked_sub(1).ok_or(Fault::Terms)?;
    } else {
        require!(a.migration.migrated < a.migration.expected, Fault::Terms);
        grow_account(&info, MEMBER_V2, &a.governor, &a.system_program)?;
        write_override(&a.membership, value)?;
        a.migration.migrated += 1;
    }
    if follows {
        a.bucket
            .change(&mut a.policy, a.market.terms.max_lev, !rollback)?;
        a.migration.followers = if rollback {
            a.migration.followers.checked_sub(1)
        } else {
            a.migration.followers.checked_add(1)
        }
        .ok_or(Fault::Terms)?;
    }
    Ok(())
}

#[derive(Accounts)]
pub struct FinishMaintenanceMigration<'info> {
    #[account(mut)]
    pub governor: Signer<'info>,
    #[account(mut,has_one=governor)]
    pub registry: Account<'info, Registry>,
    #[account(seeds=[b"maintenance",registry.key().as_ref()],bump)]
    pub legacy: Account<'info, MaintenancePolicy>,
    #[account(mut,seeds=[b"maintenance_v2",registry.key().as_ref()],bump,constraint=!policy.active)]
    pub policy: Box<Account<'info, MaintenancePolicyV2>>,
    #[account(mut,close=governor,seeds=[b"maintenance_migration",registry.key().as_ref()],bump)]
    pub migration: Account<'info, MaintenanceMigration>,
}

pub fn finish(ctx: Context<FinishMaintenanceMigration>, abort: bool) -> Result<()> {
    let a = ctx.accounts;
    let phase = if abort {
        require!(
            a.migration.migrated == 0
                && a.migration.followers == 0
                && a.policy.highest_leverage == 0,
            Fault::Terms
        );
        a.policy.close(a.governor.to_account_info())?;
        0
    } else {
        require!(
            a.migration.migrated == a.migration.expected
                && a.migration.followers as usize == a.legacy.markets.len(),
            Fault::Terms
        );
        a.policy.validate_default(a.policy.default_bps)?;
        a.policy.active = true;
        2
    };
    a.registry.to_account_info().try_borrow_mut_data()?[REGISTRY_BASE] = phase;
    Ok(())
}

#[event]
pub struct MarketMaintenanceChangedV2 {
    pub registry: Pubkey,
    pub market: Pubkey,
    pub maintenance_override: Option<u16>,
    pub effective_terms: Risk,
}

#[derive(Accounts)]
#[instruction(daily:u16,reward:u16,max_leverage:u16)]
pub struct MarketRiskV2<'info> {
    #[account(mut, constraint=registry.risk==signer.key() || registry.governor==signer.key() @ Fault::Denied)]
    pub signer: Signer<'info>,
    pub registry: Account<'info, Registry>,
    #[account(mut)]
    pub market: Account<'info, Market>,
    #[account(mut,has_one=registry,has_one=market,seeds=[b"membership",market.key().as_ref()],bump)]
    pub membership: Account<'info, Membership>,
    #[account(mut,seeds=[b"maintenance_v2",registry.key().as_ref()],bump,constraint=policy.active)]
    pub policy: Box<Account<'info, MaintenancePolicyV2>>,
    #[account(init_if_needed,payer=signer,space=MaintenanceBucket::SPACE,seeds=[b"maintenance_bucket",registry.key().as_ref(),&max_leverage.to_be_bytes()[..1]],bump)]
    pub bucket: Box<Account<'info, MaintenanceBucket>>,
    pub system_program: Program<'info, System>,
    #[account(mut,seeds=[b"maintenance_bucket",registry.key().as_ref(),&market.terms.max_lev.to_be_bytes()[..1]],bump)]
    pub previous_bucket: Option<Box<Account<'info, MaintenanceBucket>>>,
}

pub fn update_market(
    ctx: Context<MarketRiskV2>,
    daily: u16,
    reward: u16,
    max_lev: u16,
    value: Option<u16>,
) -> Result<()> {
    let a = ctx.accounts;
    validate_market_layout(&a.market)?;
    let terms = Risk {
        daily,
        reward,
        max_lev,
        maintenance: value.unwrap_or(a.policy.default_bps),
    };
    require!(terms.valid(), Fault::Terms);
    let previous = a.market.terms.max_lev;
    let inherited = read_override(&a.membership)?.is_none();
    let separate = inherited && previous >> 8 != max_lev >> 8;
    require!(a.previous_bucket.is_some() == separate, Fault::Terms);
    if inherited {
        let bucket = match a.previous_bucket.as_deref_mut() {
            Some(bucket) => bucket,
            None => &mut a.bucket,
        };
        bucket.change(&mut a.policy, previous, false)?;
    }
    if value.is_none() {
        a.bucket.change(&mut a.policy, max_lev, true)?;
    }
    write_override(&a.membership, value)?;
    a.market.terms = terms;
    emit!(MarketMaintenanceChangedV2 {
        registry: a.registry.key(),
        market: a.market.key(),
        maintenance_override: value,
        effective_terms: terms
    });
    Ok(())
}

pub fn terms_for_order<'a, 'info>(
    market: &Account<Market>,
    member: Option<&Account<Membership>>,
    remaining: &'a [AccountInfo<'info>],
    needs_terms: bool,
) -> Result<(Risk, &'a [AccountInfo<'info>])> {
    let mut terms = market.terms;
    if !market.managed {
        return Ok((terms, remaining));
    }
    let Some(member) = member else {
        require!(!needs_terms, Fault::Denied);
        return Ok((terms, remaining));
    };
    require_keys_eq!(member.market, market.key(), Fault::Denied);
    require_keys_eq!(
        member.key(),
        Pubkey::find_program_address(&[b"membership", market.key().as_ref()], &crate::ID).0,
        Fault::Denied
    );
    if member.to_account_info().data_len() == MEMBER_BASE {
        return Ok((terms, remaining));
    }
    validate_market_layout(market)?;
    let value = read_override(member)?;
    let address =
        Pubkey::find_program_address(&[b"maintenance_v2", member.registry.as_ref()], &crate::ID).0;
    if let Some((info, rest)) = remaining
        .split_first()
        .filter(|(info, _)| info.key() == address)
    {
        require_keys_eq!(*info.owner, crate::ID, Fault::Denied);
        let data = info.try_borrow_data()?;
        require!(data.len() == MaintenancePolicyV2::SPACE, Fault::Terms);
        let policy = MaintenancePolicyV2::try_deserialize(&mut &data[..])?;
        terms.maintenance = value.unwrap_or(policy.default_bps);
        require!(terms.valid(), Fault::Terms);
        return Ok((terms, rest));
    }
    require!(!needs_terms, Fault::Terms);
    Ok((terms, remaining))
}

pub fn activate_market(ctx: Context<ActivateV2>, require_new_pair: bool) -> Result<()> {
    let a = ctx.accounts;
    validate_market_layout(&a.market)?;
    if require_new_pair {
        require_keys_eq!(a.pair.current, Pubkey::default(), Fault::Denied);
    }
    a.market.terms.maintenance = a.policy.default_bps;
    require!(a.market.terms.valid(), Fault::Terms);
    a.bucket
        .change(&mut a.policy, a.market.terms.max_lev, true)?;
    a.membership.registry = a.registry.key();
    a.membership.market = a.market.key();
    write_override(&a.membership, None)?;
    a.market.managed = true;
    emit!(VersionActivated {
        registry: a.registry.key(),
        pair: a.pair.key(),
        previous: a.pair.current,
        current: a.market.key()
    });
    a.pair.current = a.market.key();
    emit!(MarketMaintenanceChangedV2 {
        registry: a.registry.key(),
        market: a.market.key(),
        maintenance_override: None,
        effective_terms: a.market.terms
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicates_and_last_member_across_groups() {
        let mut policy = MaintenancePolicyV2 {
            default_bps: 0,
            highest_leverage: 0,
            active: true,
            occupied_groups: [0; 4],
            group_max: [0; 256],
        };
        let mut lower = MaintenanceBucket {
            counts: [0; 256],
            occupied: [0; 4],
        };
        let mut upper = MaintenanceBucket {
            counts: [0; 256],
            occupied: [0; 4],
        };
        lower.change(&mut policy, 100, true).unwrap();
        assert!(policy.validate_default(100).is_err());
        upper.change(&mut policy, u16::MAX, true).unwrap();
        upper.change(&mut policy, u16::MAX, true).unwrap();
        upper.change(&mut policy, u16::MAX, false).unwrap();
        assert_eq!(policy.highest_leverage, u16::MAX);
        upper.change(&mut policy, u16::MAX, false).unwrap();
        assert_eq!(policy.highest_leverage, 100);
        lower.change(&mut policy, 100, false).unwrap();
        assert_eq!(policy.highest_leverage, 0);
        assert!(policy.validate_default(9999).is_ok());
        assert!(policy.validate_default(10000).is_err());
    }
}
