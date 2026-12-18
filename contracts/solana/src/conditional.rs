use super::*;

#[account]
#[derive(InitSpace)]
pub struct ConditionalBook {
    pub next_id: u64,
    pub reserved: u128,
}

#[account]
#[derive(InitSpace)]
pub struct ConditionalTier {
    pub wallet: Pubkey,
    pub owner: Pubkey,
    pub market: Pubkey,
    pub round: u64,
    pub id: u64,
    pub revision: u64,
    pub quantity: u128,
    pub take_profit: u128,
    pub stop_loss: u128,
    pub accepts_shares: bool,
}

#[derive(Accounts)]
#[instruction(round: u64, id: u64)]
pub struct SetConditionalTier<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,
    pub market: Account<'info, Market>,
    #[account(seeds=[b"net",market.key().as_ref(),owner.key().as_ref()], bump)]
    pub net: Account<'info, NetPosition>,
    #[account(token::mint=market.quote,token::authority=owner)]
    pub wallet: Account<'info, TokenAccount>,
    #[account(init_if_needed,payer=owner,space=8+ConditionalBook::INIT_SPACE,seeds=[b"tp-sl-book",net.key().as_ref(),&round.to_le_bytes()],bump)]
    pub book: Account<'info, ConditionalBook>,
    #[account(init_if_needed,payer=owner,space=8+ConditionalTier::INIT_SPACE,seeds=[b"tp-sl",book.key().as_ref(),&id.to_le_bytes()],bump)]
    pub tier: Account<'info, ConditionalTier>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct CancelConditionalTier<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,
    #[account(seeds=[b"net",tier.market.as_ref(),owner.key().as_ref()],bump)]
    pub net: Account<'info, NetPosition>,
    #[account(mut,seeds=[b"tp-sl-book",net.key().as_ref(),&tier.round.to_le_bytes()],bump)]
    pub book: Account<'info, ConditionalBook>,
    #[account(mut,has_one=owner,close=owner,seeds=[b"tp-sl",book.key().as_ref(),&tier.id.to_le_bytes()],bump)]
    pub tier: Account<'info, ConditionalTier>,
}

#[event]
pub struct ConditionalTierSetV1 {
    pub tier: Pubkey,
    pub owner: Pubkey,
    pub market: Pubkey,
    pub round: u64,
    pub id: u64,
    pub revision: u64,
    pub quantity: u128,
    pub take_profit: u128,
    pub stop_loss: u128,
    pub accepts_shares: bool,
}

#[event]
pub struct ConditionalTierCancelledV1 {
    pub tier: Pubkey,
    pub owner: Pubkey,
    pub market: Pubkey,
    pub round: u64,
    pub id: u64,
    pub revision: u64,
}

pub fn set(
    ctx: Context<SetConditionalTier>,
    round: u64,
    id: u64,
    revision: u64,
    quantity: u128,
    take_profit: u128,
    stop_loss: u128,
    accepts_shares: bool,
) -> Result<()> {
    let accounts = ctx.accounts;
    let net = &accounts.net;
    require!(
        round != 0 && net.round == round && net.quantity > 0,
        Fault::PositionRound
    );
    require!(
        quantity > 0 && (take_profit > 0 || stop_loss > 0) && (take_profit > 0 || !accepts_shares),
        Fault::Terms
    );
    let mark = prices::mark(
        &accounts.market,
        ctx.remaining_accounts,
        Clock::get()?.unix_timestamp,
    )?;
    let long = net.position.long;
    require!(
        take_profit == 0
            || if long {
                take_profit > mark
            } else {
                take_profit < mark
            },
        Fault::Terms
    );
    require!(
        stop_loss == 0
            || if long {
                stop_loss < mark
            } else {
                stop_loss > mark
            },
        Fault::Terms
    );
    let book = &mut accounts.book;
    let tier = &mut accounts.tier;
    require!(tier.revision == revision, Fault::Terms);
    if revision == 0 {
        require!(book.next_id.checked_add(1) == Some(id), Fault::Terms);
        book.next_id = id;
    }
    book.reserved = book
        .reserved
        .checked_sub(tier.quantity)
        .and_then(|q| q.checked_add(quantity))
        .ok_or(Fault::Terms)?;
    require!(book.reserved <= net.quantity, Fault::ReduceOnly);
    let revision = revision.checked_add(1).ok_or(Fault::Terms)?;
    tier.set_inner(ConditionalTier {
        wallet: accounts.wallet.key(),
        owner: accounts.owner.key(),
        market: accounts.market.key(),
        round,
        id,
        revision,
        quantity,
        take_profit,
        stop_loss,
        accepts_shares,
    });
    emit!(ConditionalTierSetV1 {
        tier: tier.key(),
        owner: tier.owner,
        market: tier.market,
        round: tier.round,
        id: tier.id,
        revision,
        quantity,
        take_profit,
        stop_loss,
        accepts_shares
    });
    Ok(())
}

pub fn cancel(ctx: Context<CancelConditionalTier>, revision: u64) -> Result<()> {
    let tier = &ctx.accounts.tier;
    require!(revision == tier.revision, Fault::Terms);
    let book = &mut ctx.accounts.book;
    book.reserved = book
        .reserved
        .checked_sub(tier.quantity)
        .ok_or(Fault::Terms)?;
    emit!(ConditionalTierCancelledV1 {
        tier: tier.key(),
        owner: tier.owner,
        market: tier.market,
        round: tier.round,
        id: tier.id,
        revision
    });
    Ok(())
}

#[derive(Accounts)]
pub struct ExecuteConditionalTier<'info> {
    pub executor: Signer<'info>,
    /// CHECK: bound to the stored order, receives only its account rent.
    #[account(mut, address=tier.owner)]
    pub owner: UncheckedAccount<'info>,
    #[account(mut, address=tier.market, has_one=custody)]
    pub market: Account<'info, Market>,
    #[account(mut,seeds=[b"net",market.key().as_ref(),owner.key().as_ref()],bump)]
    pub net: Account<'info, NetPosition>,
    #[account(mut,seeds=[b"tp-sl-book",net.key().as_ref(),&tier.round.to_le_bytes()],bump)]
    pub book: Account<'info, ConditionalBook>,
    #[account(mut,close=owner,seeds=[b"tp-sl",book.key().as_ref(),&tier.id.to_le_bytes()],bump)]
    pub tier: Account<'info, ConditionalTier>,
    #[account(mut,token::mint=market.quote,token::authority=market)]
    pub custody: Account<'info, TokenAccount>,
    #[account(mut,token::mint=market.quote,token::authority=owner, address=tier.wallet)]
    pub wallet: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
}

#[event]
pub struct ConditionalTierFilledV1 {
    pub tier: Pubkey,
    pub owner: Pubkey,
    pub market: Pubkey,
    pub round: u64,
    pub id: u64,
    pub revision: u64,
    pub take_profit: bool,
    pub mark: u128,
    pub reduced: u128,
    pub paid: u64,
    pub unpaid: [u64; 4],
}

pub fn execute<'info>(ctx: Context<'_, '_, '_, 'info, ExecuteConditionalTier<'info>>, revision: u64) -> Result<()> {
    let a = ctx.accounts;
    let tier = &a.tier;
    let (remaining, suffix) = hooks::split_suffix(&a.market, ctx.remaining_accounts)?;
    let session = if suffix.is_empty() { None } else {
        Some(hooks::Session::from_parts(a.market.to_account_info(), a.token_program.to_account_info(),
            a.custody.to_account_info(), a.owner.to_account_info(), a.wallet.to_account_info(), suffix, false)?)
    };
    let m = &mut a.market;
    let n = &mut a.net;
    let now = Clock::get()?.unix_timestamp;
    require!(
        tier.revision == revision && tier.round == n.round && n.quantity > 0,
        Fault::PositionRound
    );
    require!(
        (m.net_ready || m.collateral == m.indexed_margin) && n.legacy_margin == 0,
        Fault::Denied
    );
    let (stake_accounts, feeds) = stake::split(m, remaining, true)?;
    let mark = prices::mark(m, feeds, now)?;
    let long = n.position.long;
    let tp = tier.take_profit != 0
        && if long {
            mark >= tier.take_profit
        } else {
            mark <= tier.take_profit
        };
    let sl = tier.stop_loss != 0
        && if long {
            mark <= tier.stop_loss
        } else {
            mark >= tier.stop_loss
        };
    require!(tp || sl, Fault::Price);
    require!(!n.result(mark, now, m.vault).liquidation, Fault::Exit);
    let old_margin = n.position.margin;
    let old_cost = n.cost;
    let before_balances = Balances {
        collateral: m.collateral,
        vault: m.vault,
        fees: m.fees,
        wallet: a.wallet.amount,
    };
    let duration = (now - n.position.opened).max(0) as u64;
    n.fee_numerator = netting::narrow(
        math::Wide::from(n.fee_numerator)
            + math::Wide::from(n.cost) * n.position.terms.daily * duration,
    )?;
    n.position.opened = now;
    let reduced = tier.quantity.min(n.quantity);
    if let Some(s)=&session {s.facts(m,stake_accounts,0,mark,n.round)?;}
    let trade = hooks::settlement_before(session.as_ref(), m, a.owner.key(), reduced)?;
    let mut r = netting::reduce_slice(n, m, reduced, mark, now)?;
    let unpaid = if r.loss {
        math::Wide::zero()
    } else {
        math::Wide(r.magnitude) - r.paid
    };
    require!(
        !tp || unpaid.is_zero() || (tier.accepts_shares && m.stake_enabled),
        Fault::Terms
    );
    let closing = execution_fee(reduced, mark, m.close_bps)?.min(r.payout.into()) as u64;
    m.fees = m.fees.checked_add(closing).ok_or(Fault::Terms)?;
    stake::book(m, stake_accounts, a.owner.key(), &r, 0, closing)?;
    hooks::settlement_after(session.as_ref(), m, trade, stake_accounts, &r, closing, mark)?;
    r.payout -= closing;
    require!(
        n.quantity == 0 || !n.result(mark, now, m.vault).liquidation,
        Fault::Exit
    );
    m.collateral = m.collateral - old_margin + n.position.margin;
    m.net_ready = true;
    n.version = n.version.checked_add(1).ok_or(Fault::Terms)?;
    if r.payout > 0 {
        let bump = [m.bump];
        let seeds: &[&[u8]] = &[
            b"market",
            m.admin.as_ref(),
            m.base.as_ref(),
            m.quote.as_ref(),
            &bump,
        ];
        token::transfer(
            CpiContext::new_with_signer(
                a.token_program.to_account_info(),
                Transfer {
                    from: a.custody.to_account_info(),
                    to: a.wallet.to_account_info(),
                    authority: m.to_account_info(),
                },
                &[seeds],
            ),
            r.payout,
        )?;
        a.wallet.reload()?;
    }
    if n.quantity == 0 {
        emit!(Settled {
            position: n.key(),
            price: mark,
            result: r.clone()
        });
        emit!(PositionClosed {
            market: m.key(),
            position: n.key(),
            owner: a.owner.key(),
            executor: a.executor.key(),
            margin: old_margin,
            mark,
            result: r.clone(),
            collateral_after: m.collateral,
            vault_after: m.vault,
            fees_after: m.fees
        });
    }
    emit!(PositionChange {
        market: m.key(),
        position: n.key(),
        owner: a.owner.key(),
        actor: a.executor.key(),
        wallet: a.wallet.key(),
        closing: n.quantity == 0,
        long,
        entry: n.position.entry,
        exit_price: mark,
        notional_before: old_cost,
        notional_after: n.cost,
        loss: r.loss,
        magnitude: r.magnitude,
        before_balances,
        after_balances: Balances {
            collateral: m.collateral,
            vault: m.vault,
            fees: m.fees,
            wallet: a.wallet.amount
        }
    });
    emit!(NetFill {
        market: m.key(),
        owner: a.owner.key(),
        version: n.version,
        reduced,
        added: 0,
        quantity: n.quantity,
        cost: n.cost,
        margin: n.position.margin,
        leverage: n.position.lev,
        long,
        debit: -i128::from(r.payout),
        entry: n.position.entry,
        accrued: if n.quantity == 0 {
            [0; 4]
        } else {
            n.result(mark, now, m.vault).accrued
        },
        maintenance: n.position.terms.maintenance,
        pnl_remainder: n.pnl_remainder
    });
    a.book.reserved = a
        .book
        .reserved
        .checked_sub(tier.quantity)
        .ok_or(Fault::Terms)?;
    emit!(ConditionalTierFilledV1 {
        tier: tier.key(),
        owner: tier.owner,
        market: tier.market,
        round: tier.round,
        id: tier.id,
        revision,
        take_profit: tp,
        mark,
        reduced,
        paid: r.paid,
        unpaid: unpaid.0
    });
    Ok(())
}
