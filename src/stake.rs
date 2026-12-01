use super::*;
use math::Wide;

mod big {
    uint::construct_uint! {pub struct Product(8);}
}
use big::Product;

fn ratio(a: Wide, b: Wide, d: Wide) -> Result<Wide> {
    let widen = |v: Wide| Product([v.0[0], v.0[1], v.0[2], v.0[3], 0, 0, 0, 0]);
    let q = widen(a) * widen(b) / widen(d);
    require!(q.bits() <= 256, Fault::Terms);
    Ok(Wide([q.0[0], q.0[1], q.0[2], q.0[3]]))
}
const INDEX: u128 = 10u128.pow(36);

#[account]
#[derive(Default)]
pub struct StakePool {
    pub shares: [u64; 4],
    pub principal: [u64; 4],
    pub cash: u64,
    pub index: [u64; 4],
}
#[account]
#[derive(Default)]
pub struct StakeBalance {
    pub shares: [u64; 4],
    pub principal: [u64; 4],
    pub index: [u64; 4],
    pub earned: u64,
}
#[account]
pub struct StakeBalanceV2 {
    pub balance: StakeBalance,
    pub market: Pubkey,
    pub owner: Pubkey,
}

fn read_balance(bytes: &[u8], market: Pubkey, owner: Pubkey) -> Result<StakeBalance> {
    if bytes.len() == 112 {
        return StakeBalance::try_deserialize(&mut &bytes[..]);
    }
    require!(bytes.len() == 176, Fault::Terms);
    let value = StakeBalanceV2::try_deserialize(&mut &bytes[..])?;
    require!(value.market == market && value.owner == owner, Fault::Denied);
    Ok(value.balance)
}

#[derive(Accounts)]
pub struct MigrateStakeBalance<'info> {
    #[account(mut)]
    pub payer: Signer<'info>,
    pub market: Account<'info, Market>,
    /// CHECK: The existing stake PDA authenticates the supplied wallet.
    pub owner: UncheckedAccount<'info>,
    /// CHECK: PDA, program owner, layout and embedded keys are checked.
    #[account(mut, owner=crate::ID, seeds=[b"stake",market.key().as_ref(),owner.key().as_ref()],bump)]
    pub stake: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

pub fn migrate_balance(a: &MigrateStakeBalance) -> Result<()> {
    let target = a.stake.to_account_info();
    let balance = read_balance(&target.try_borrow_data()?, a.market.key(), a.owner.key())?;
    if target.data_len() == 176 { return Ok(()); }
    let rent = Rent::get()?.minimum_balance(176).saturating_sub(target.lamports());
    if rent > 0 {
        anchor_lang::system_program::transfer(CpiContext::new(
            a.system_program.to_account_info(),
            anchor_lang::system_program::Transfer {from:a.payer.to_account_info(), to:target.clone()},
        ), rent)?;
    }
    target.resize(176)?;
    StakeBalanceV2 {balance, market:a.market.key(), owner:a.owner.key()}
        .try_serialize(&mut &mut target.try_borrow_mut_data()?[..])?;
    Ok(())
}

impl StakeBalance {
    fn claimable(&self, pool: &StakePool) -> Result<u64> {
        let earned = ratio(
            Wide(self.shares),
            Wide(pool.index) - Wide(self.index),
            INDEX.into(),
        )?;
        require!(earned <= Wide::from(u64::MAX), Fault::Terms);
        self.earned
            .checked_add(earned.as_u64())
            .ok_or(error!(Fault::Terms))
    }
    fn mint(&mut self, pool: &mut StakePool, unpaid: Wide) -> Result<()> {
        let supply = Wide(pool.shares);
        let minted = if supply.is_zero() {
            unpaid
                .checked_mul(Wide::from(10u128.pow(18)))
                .ok_or(Fault::Terms)?
        } else {
            ratio(unpaid, supply, Wide(pool.principal) + pool.cash)?
        };
        require!(!minted.is_zero(), Fault::Terms);
        self.earned = self.claimable(pool)?;
        self.index = pool.index;
        self.shares = (Wide(self.shares) + minted).0;
        self.principal = (Wide(self.principal) + unpaid).0;
        pool.shares = (supply + minted).0;
        pool.principal = (Wide(pool.principal) + unpaid).0;
        Ok(())
    }
}

#[derive(Accounts)]
pub struct EnableStake<'info> {
    pub control: Control<'info>,
    #[account(mut,address=control.signer.key())]
    pub payer: Signer<'info>,
    #[account(init_if_needed,payer=payer,space=112,seeds=[b"stake_pool",control.market.key().as_ref()],bump)]
    pub pool: Account<'info, StakePool>,
    pub system_program: Program<'info, System>,
}
#[derive(Accounts)]
pub struct InitStake<'info> {
    pub market: Account<'info, Market>,
    #[account(mut)]
    pub owner: Signer<'info>,
    #[account(init_if_needed,payer=owner,space=176,seeds=[b"stake",market.key().as_ref(),owner.key().as_ref()],bump)]
    pub stake: Account<'info, StakeBalanceV2>,
    pub system_program: Program<'info, System>,
}
#[derive(Accounts)]
pub struct RedeemStake<'info> {
    pub funds: Funds<'info>,
    #[account(mut,seeds=[b"stake_pool",funds.market.key().as_ref()],bump)]
    pub pool: Account<'info, StakePool>,
    /// CHECK: read_balance validates both versions before settlement.
    #[account(mut,owner=crate::ID,seeds=[b"stake",funds.market.key().as_ref(),funds.actor.key().as_ref()],bump)]
    pub stake: UncheckedAccount<'info>,
    /// CHECK: authenticated quote recipient also receives account rent.
    #[account(mut,address=funds.actor.key())]
    pub owner: UncheckedAccount<'info>,
}
pub fn redeem(a: &mut RedeemStake, minimum: u64) -> Result<()> {
    let p = &mut a.pool;
    let s = read_balance(&a.stake.try_borrow_data()?, a.funds.market.key(), a.owner.key())?;
    require!(!Wide(s.shares).is_zero(), Fault::Terms);
    let earned = s.claimable(p)?;
    require!(earned >= minimum, Fault::Terms);
    p.cash -= earned;
    p.shares = (Wide(p.shares) - Wide(s.shares)).0;
    p.principal = (Wide(p.principal) - Wide(s.principal)).0;
    let mut dust = 0;
    if Wide(p.shares).is_zero() {
        dust = p.cash;
        a.funds.market.vault += p.cash;
        p.set_inner(StakePool::default());
    }
    emit!(StakeRedeemed { market: a.funds.market.key(), owner: a.owner.key(), shares: s.shares, payout: earned, dust });
    a.funds.pay(earned)?;
    let stake = a.stake.to_account_info();
    let recipient = a.owner.to_account_info();
    let total = recipient.lamports().checked_add(stake.lamports()).ok_or(Fault::Terms)?;
    **recipient.try_borrow_mut_lamports()? = total;
    **stake.try_borrow_mut_lamports()? = 0;
    stake.resize(0)?;
    stake.assign(&anchor_lang::system_program::ID);
    Ok(())
}

/// Enabled markets prefix execution accounts with the pool PDA, then the trader PDA on voluntary exits/orders.
pub fn split<'a, 'i>(
    market: &Account<Market>,
    accounts: &'a [AccountInfo<'i>],
    trader: bool,
) -> Result<(&'a [AccountInfo<'i>], &'a [AccountInfo<'i>])> {
    let count = if market.stake_enabled {
        1 + usize::from(trader)
    } else {
        0
    };
    let count = count + if fees::needs_global(market) { 2 } else { 0 };
    require!(accounts.len() >= count, Fault::Terms);
    Ok(accounts.split_at(count))
}

pub(crate) fn effective_split<'a, 'i>(m: &Account<Market>, accounts: &'a [AccountInfo<'i>]) -> Result<(FeeSplit, &'a [AccountInfo<'i>])> {
    let (items, rest) = fees::resolve(m, accounts)?;
    Ok((items[2], rest))
}

pub fn book(
    m: &mut Account<Market>,
    accounts: &[AccountInfo],
    owner: Pubkey,
    r: &Settlement,
    opening: u64,
    closing: u64,
) -> Result<()> {
    let (splits, accounts) = fees::resolve(m, accounts)?;
    let key = m.key();
    let distribute = |m: &mut Market, has_shares| {
        let mut reserved = 0;
        for (item, amount) in [opening, closing, r.fee].into_iter().enumerate() {
            if amount == 0 { continue; }
            let (vault, stake, platform) = splits[item].allocate(amount, has_shares);
            m.fees -= amount - platform;
            m.vault += vault;
            reserved += stake;
            emit!(FeesAllocated { market: key, management: item == 2, charged: amount, vault, stake, platform });
            emit!(ItemFeeAllocated { market: key, item: item as u8, charged: amount, split: splits[item], vault, stake, platform });
        }
        reserved
    };
    if !m.stake_enabled {
        distribute(m, false);
        emit!(LossAllocated { market: key, liquidation: r.liquidation, charged: r.deposit, vault: r.deposit, stake: 0 });
        return Ok(());
    }
    let check = |info: &AccountInfo, seeds: &[&[u8]]| -> Result<()> {
        require!(
            info.is_writable
                && info.owner == &crate::ID
                && info.key() == Pubkey::find_program_address(seeds, &crate::ID).0,
            Fault::Denied
        );
        Ok(())
    };
    let account = accounts.first().ok_or(Fault::Terms)?;
    check(account, &[b"stake_pool", key.as_ref()])?;
    let mut data = account.try_borrow_mut_data()?;
    let mut pool = StakePool::try_deserialize(&mut &data[..])?;
    let has_shares = !Wide(pool.shares).is_zero();
    let fees = distribute(m, has_shares);
    let mut loss_cut = 0;
    if has_shares {
        let cut = |v: u64| (u128::from(v) * u128::from(m.stake_bps) / 10000) as u64;
        let loss = cut(r.deposit);
        loss_cut = loss;
        let revenue = fees + loss;
        m.vault -= loss;
        pool.cash += revenue;
        pool.index = (Wide(pool.index) + ratio(revenue.into(), INDEX.into(), Wide(pool.shares))?).0;
        emit!(StakeRevenue { market: key, fees, loss, cash: pool.cash, index: pool.index, shares: pool.shares });
    }
    emit!(LossAllocated { market: key, liquidation: r.liquidation, charged: r.deposit, vault: r.deposit - loss_cut, stake: loss_cut });
    if !r.loss && !r.liquidation && Wide(r.magnitude) > Wide::from(r.paid) {
        let user = accounts.get(1).ok_or(Fault::Terms)?;
        check(user, &[b"stake", key.as_ref(), owner.as_ref()])?;
        let mut bytes = user.try_borrow_mut_data()?;
        let mut stake = read_balance(&bytes, key, owner)?;
        let before = Wide(stake.shares);
        stake.mint(&mut pool, Wide(r.magnitude) - r.paid)?;
        emit!(StakeMinted { market: key, owner, unpaid: (Wide(r.magnitude) - r.paid).0, shares: (Wide(stake.shares) - before).0 });
        AnchorSerialize::serialize(&stake, &mut &mut bytes[8..112])?;
    }
    pool.try_serialize(&mut &mut data[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_stake_cannot_claim_existing_cash() {
        let mut pool = StakePool::default();
        let mut old = StakeBalance::default();
        let mut new = StakeBalance::default();
        old.mint(&mut pool, 100.into()).unwrap();
        pool.cash = 20;
        pool.index = ratio(20.into(), INDEX.into(), Wide(pool.shares)).unwrap().0;
        new.mint(&mut pool, 120.into()).unwrap();
        assert_eq!(old.shares, new.shares);
        assert_eq!(old.claimable(&pool).unwrap(), 20);
        assert_eq!(new.claimable(&pool).unwrap(), 0);
        pool.index =
            (Wide(pool.index) + ratio(10.into(), INDEX.into(), Wide(pool.shares)).unwrap()).0;
        assert_eq!(old.claimable(&pool).unwrap(), 25);
        assert_eq!(new.claimable(&pool).unwrap(), 5);
    }
}
