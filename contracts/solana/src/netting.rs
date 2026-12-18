use super::*;
use math::Wide;

const SCALE: u128 = 10u128.pow(30);
pub(crate) const PERIOD: u128 = 864000000;

pub(crate) fn narrow(n: Wide) -> Result<u128> {
    require!(n <= Wide::from(u128::MAX), Fault::Terms);
    Ok(n.as_u128())
}
fn portion(value: u128, part: u128, total: u128) -> Result<u128> {
    narrow(Wide::from(value) * Wide::from(part) / Wide::from(total))
}

#[account(discriminator = [40, 142, 156, 237, 36, 70, 59, 90])]
pub struct NetPosition {
    pub position: Position,
    pub version: u64,
    pub quantity: u128,
    pub cost: u128,
    pub fee_numerator: u128,
    pub legacy_margin: u64,
    pub pnl_remainder: i128,
    pub round: u64,
}

impl NetPosition {
    fn profit(&self, price: u128) -> (bool, Wide, i128) {
        let mut value = Wide::from(self.quantity) * Wide::from(price);
        let mut basis = Wide::from(self.cost) * Wide::from(SCALE);
        let carry = Wide::from(self.pnl_remainder.unsigned_abs());
        if (self.pnl_remainder >= 0) == self.position.long {
            value += carry;
        } else {
            basis += carry;
        }
        let below = value < basis;
        let loss = below == self.position.long;
        let numerator = if below { basis - value } else { value - basis };
        let amount = numerator / Wide::from(SCALE);
        let fraction = (numerator % Wide::from(SCALE)).as_u128() as i128;
        (
            loss && !amount.is_zero(),
            amount,
            if loss { -fraction } else { fraction },
        )
    }

    pub fn result(&self, price: u128, now: i64, vault: u64) -> Settlement {
        let p = &self.position;
        let (loss, amount, _) = self.profit(price);
        let accrued = Wide::from(self.fee_numerator)
            + Wide::from(self.cost) * p.terms.daily * (now - p.opened).max(0) as u64;
        math::settle(
            p,
            self.cost.into(),
            amount,
            loss,
            accrued / Wide::from(PERIOD),
            vault,
        )
    }
}

pub(crate) fn reduce_slice(n: &mut NetPosition, m: &mut Market, reduced: u128, mark: u128, now: i64) -> Result<Settlement> {
                let mut slice = n.clone();
                slice.position.margin = portion(n.position.margin.into(), reduced, n.quantity)? as u64;
                slice.cost = portion(n.cost, reduced, n.quantity)?;
                slice.fee_numerator = portion(n.fee_numerator, reduced, n.quantity)?;
                slice.quantity = reduced;
                require!(slice.position.margin > 0 && slice.cost > 0, Fault::Terms);
                if reduced < n.quantity {
                    slice.position.terms.daily = 0;
                }
                let r = slice.result(mark, now, m.vault);
                require!(!r.liquidation, Fault::Exit);
                m.vault = m.vault - r.paid + r.deposit;
                m.fees += r.fee;
                n.position.margin -= slice.position.margin;
                n.quantity -= reduced;
                n.pnl_remainder = if n.quantity == 0 {
                    0
                } else {
                    slice.profit(mark).2
                };
                n.cost -= slice.cost;
                n.fee_numerator -= if n.quantity == 0 {
                    slice.fee_numerator
                } else {
                    slice.fee_numerator / PERIOD * PERIOD
                };
    Ok(r)
}

#[derive(Accounts)]
pub struct NetOrder<'info> {
    pub funds: Funds<'info>,
    #[account(init_if_needed,payer=payer,space=210,seeds=[b"net",funds.market.key().as_ref(),funds.actor.key().as_ref()],bump)]
    pub net: Account<'info, NetPosition>,
    #[account(mut,address=funds.actor.key())]
    pub payer: Signer<'info>,
    pub system_program: Program<'info, System>,
    pub membership: Option<Account<'info, Membership>>,
    pub asset: Option<Account<'info, Asset>>,
    pub pair: Option<Account<'info, Pair>>,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct OrderArgs {
    pub quantity: u128,
    pub buy: bool,
    pub leverage: u16,
    pub version: u64,
    pub limit: u128,
    pub deadline: i64,
    pub max_debit: i128,
}

#[event(discriminator = [138, 148, 220, 241, 61, 75, 67, 67])]
#[derive(Clone)]
pub struct NetFill {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub version: u64,
    pub reduced: u128,
    pub added: u128,
    pub quantity: u128,
    pub cost: u128,
    pub margin: u64,
    pub leverage: u16,
    pub long: bool,
    pub debit: i128,
    pub entry: u128,
    pub accrued: [u64; 4],
    pub maintenance: u16,
    pub pnl_remainder: i128,
}

#[event]
pub struct PositionRoundStarted {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub round: u64,
}

#[derive(Accounts)]
pub struct BuilderOrder<'info> {
    pub order: NetOrder<'info>,
    #[account(mut, constraint=builder_wallet.mint == order.funds.market.quote, constraint=builder_wallet.key() != order.funds.custody.key())]
    pub builder_wallet: Account<'info, TokenAccount>,
}

pub fn execution_fee(quantity: u128, mark: u128, rate: u16) -> Result<u128> {
    if rate == 0 {
        return Ok(0);
    }
    let notional = Wide::from(quantity) * Wide::from(mark) / Wide::from(SCALE);
    narrow(notional * Wide::from(rate) / Wide::from(10000))
}

impl<'info> NetOrder<'info> {
    fn admits(&self) -> bool {
        let m = &self.funds.market;
        if m.paused {
            return false;
        }
        if !m.managed {
            return true;
        }
        let (Some(membership), Some(asset), Some(pair)) =
            (&self.membership, &self.asset, &self.pair)
        else {
            return false;
        };
        let key = |seeds: &[&[u8]]| Pubkey::find_program_address(seeds, &crate::ID).0;
        membership.market == m.key()
            && membership.key() == key(&[b"membership", m.key().as_ref()])
            && asset.key() == key(&[b"asset", membership.registry.as_ref(), m.quote.as_ref()])
            && asset.collateral
            && pair.key()
                == key(&[
                    b"pair",
                    membership.registry.as_ref(),
                    m.base.as_ref(),
                    m.quote.as_ref(),
                ])
            && pair.current == m.key()
    }

    pub fn execute(
        &mut self,
        args: OrderArgs,
        adjust: bool,
        preview: bool,
        margin_delta: Option<i64>,
        feeds: &[AccountInfo<'info>],
        builder: Option<(AccountInfo<'info>, u16)>,
        reduce_round: Option<u64>,
    ) -> Result<NetFill> {
        let (feeds, suffix) = hooks::split_suffix(&self.funds.market, feeds)?;
        let session = if suffix.is_empty() { None } else {
            Some(hooks::Session::new(&self.funds, suffix, false)?)
        };
        self.execute_with_hooks(args, adjust, preview, margin_delta, feeds, builder, reduce_round, session.as_ref())
    }

    #[inline(never)]
    pub fn execute_with_hooks(
        &mut self,
        mut args: OrderArgs,
        adjust: bool,
        preview: bool,
        margin_delta: Option<i64>,
        feeds: &[AccountInfo],
        builder: Option<(AccountInfo<'info>, u16)>,
        reduce_round: Option<u64>,
        hooks: Option<&hooks::Session<'_, 'info>>,
    ) -> Result<NetFill> {
        let now = Clock::get()?.unix_timestamp;
        let needs_terms = if adjust { margin_delta.is_none() } else {
            reduce_round.is_none() && (self.net.quantity == 0 || args.buy == self.net.position.long || args.quantity > self.net.quantity)
        };
        let (terms, feeds) = maintenance_v2::terms_for_order(&self.funds.market, self.membership.as_ref(), feeds, needs_terms)?;
        let (stake_accounts, feeds) = stake::split(&self.funds.market, feeds, !adjust)?;
        let mark = prices::mark(&self.funds.market, feeds, now)?;
        let allowed = self.admits();
        let before_balances = Balances::read(&self.funds);
        let m = &mut self.funds.market;
        let n = &mut self.net;
        let snapshot = preview.then(|| ((**m).clone(), (**n).clone()));
        require!(
            (m.net_ready || m.collateral == m.indexed_margin) && n.legacy_margin == 0,
            Fault::Denied
        );
        m.net_ready = true;
        require!(
            (if adjust { n.version == args.version } else { args.version == 0 })
                && now <= args.deadline && args.leverage > 0,
            Fault::Terms
        );
        if let Some(round) = reduce_round {
            require!(round > 0 && round == n.round && n.quantity > 0, Fault::PositionRound);
            require!(!adjust && args.quantity > 0 && args.buy != n.position.long, Fault::ReduceOnly);
            args.quantity = args.quantity.min(n.quantity);
            args.leverage = n.position.lev;
        }
        let previous_round = n.round;
        let before = n.position.margin;
        let old_cost = n.cost;
        let old_entry = n.position.entry;
        let mut builder_cut = 0u64;
        let mut realized = Settlement::default();
        let mut trade = atomic_hook_interface::Trade { owner: self.funds.actor.key(), ..Default::default() };
        let mut prepaid = 0;
        let mut earn_before = 0;
        let mut available_after = 0u64;
        if n.quantity > 0 {
            require!(!n.result(mark, now, m.vault).liquidation, Fault::Exit);
            let duration = (now - n.position.opened).max(0) as u64;
            n.fee_numerator = narrow(
                Wide::from(n.fee_numerator)
                    + Wide::from(n.cost) * n.position.terms.daily * duration,
            )?;
        } else {
            require!(!adjust, Fault::Terms);
            n.position = Position {
                market: m.key(),
                owner: self.funds.actor.key(),
                margin: 0,
                lev: args.leverage,
                long: args.buy,
                opened: now,
                entry: mark,
                terms,
                rules_version: 2,
                indexed: false,
            };
        }
        n.position.opened = now;
        let mut reduced = 0;
        let mut added = 0;
        let debit;
        if adjust {
            let risk = if margin_delta.is_some_and(|v|v<0) {8} else if margin_delta.is_none() && args.leverage>n.position.lev {4} else {0};
            if risk!=0 {
                let a=m.to_account_info();
                if a.data_len()==hooks::SIZE && a.try_borrow_data()?[hooks::SIZE-65] & (risk<<4)!=0 {
                    let session=hooks.ok_or(Fault::Denied)?;
                    session.adjustment(m,stake_accounts,risk,mark,n.round,&mut trade,preview)?;
                }
            }
        }
        if let Some(delta) = margin_delta {
            require!(delta != 0 && args.leverage == n.position.lev, Fault::Terms);
            n.position.margin = before.checked_add_signed(delta).ok_or(Fault::Terms)?;
            if delta < 0 {
                let cap = m.terms.max_lev.min(n.position.terms.max_lev);
                require!(
                    cap > 0 && u128::from(n.position.margin) >= n.cost.div_ceil(cap.into()),
                    Fault::Terms
                );
            }
            debit = i128::from(delta);
        } else if adjust {
            require!(args.leverage <= m.terms.max_lev, Fault::Terms);
            // Reprice maintenance only on an owner's adjustment. Fees and rewards
            // keep their existing terms; the common post-check values actual equity.
            n.position.terms.max_lev = m.terms.max_lev;
            n.position.terms.maintenance = terms.maintenance;
            n.position.lev = args.leverage;
            debit = 0;
        } else {
            require!(
                args.quantity > 0 && args.leverage == n.position.lev,
                Fault::Terms
            );
            require!(
                args.limit == 0
                    || if args.buy {
                        mark <= args.limit
                    } else {
                        mark >= args.limit
                    },
                Fault::Price
            );
            if args.buy != n.position.long {
                reduced = n.quantity.min(args.quantity);
            }
            added = args.quantity - reduced;
            let risk = if added == 0 { 0 } else if n.quantity == 0 || reduced != 0 { 1 } else { 2 };
            if let Some(session) = hooks {
                session.facts(m,stake_accounts,risk,mark,n.round)?;
                trade.added = added;
                trade.reduced = reduced;
                trade.fees[0] = execution_fee(added, mark, m.open_bps)?.try_into().map_err(|_| Fault::Terms)?;
                let splits = fees::resolve(m, stake_accounts)?.0;
                let available = splits[0].allocate(trade.fees[0], false).2;
                (prepaid, earn_before) = session.run(m, &mut trade, false, available, preview)?;
                added = trade.added;
            } else {
                hooks::legacy(m, self.funds.actor.key(), risk)?;
            }
            if added > 0 {
                require!(allowed && args.leverage <= m.terms.max_lev, Fault::Denied);
            }
            let mut payout = 0;
            if reduced > 0 {
                realized = reduce_slice(n, m, reduced, mark, now)?;
                payout = realized.payout;
            }
            let mut deposit = 0u64;
            if added > 0 {
                if n.quantity == 0 {
                    n.round = n.round.checked_add(1).ok_or(Fault::Terms)?;
                    n.position.terms = terms;
                }
                let rounding = if args.buy { SCALE - 1 } else { 0 };
                let cost = narrow(
                    (Wide::from(added) * Wide::from(mark) + Wide::from(rounding))
                        / Wide::from(SCALE),
                )?;
                require!(cost > 0, Fault::Terms);
                deposit = cost
                    .div_ceil(args.leverage.into())
                    .try_into()
                    .map_err(|_| Fault::Terms)?;
                n.position.margin = n.position.margin.checked_add(deposit).ok_or(Fault::Terms)?;
                n.quantity = n.quantity.checked_add(added).ok_or(Fault::Terms)?;
                n.cost += cost;
                n.position.entry = portion(n.cost, SCALE, n.quantity)?;
                require!(
                    n.position.entry > 0 && n.position.entry < 1u128 << 96,
                    Fault::Price
                );
                n.position.long = args.buy;
            }
            let opening =
                u64::try_from(execution_fee(added, mark, m.open_bps)?).map_err(|_| Fault::Terms)?;
            let closing = execution_fee(reduced, mark, m.close_bps)?.min(payout.into()) as u64;
            let charged = opening.checked_add(closing).ok_or(Fault::Terms)?;
            let mut builder_open = 0;
            let mut builder_close = 0;
            if let Some((_, rate)) = &builder {
                let cap = if m.builder_cap_configured { m.configured_builder_cap } else { 100 };
                require!(*rate <= cap, Fault::Terms);
                let fee = |q| -> Result<u128> {
                    let notional = Wide::from(q) * Wide::from(mark) / Wide::from(SCALE);
                    narrow(notional * Wide::from(*rate) / Wide::from(100000))
                };
                builder_open = u64::try_from(fee(added)?).map_err(|_| Fault::Terms)?;
                builder_close = fee(reduced)?.min((payout - closing).into()) as u64;
                builder_cut = builder_open.checked_add(builder_close).ok_or(Fault::Terms)?;
            }
            m.fees = m.fees.checked_add(charged).ok_or(Fault::Terms)?;
            if !preview {
                stake::book(m, stake_accounts, self.funds.actor.key(), &realized, opening, closing)?;
            }
            if hooks.is_some() {
                trade.fees = [opening, closing, realized.fee];
                trade.loss = realized.deposit;
                trade.volume = narrow((Wide::from(added) + Wide::from(reduced)) * Wide::from(mark) / Wide::from(SCALE))?;
                let splits = fees::resolve(m, stake_accounts)?.0;
                for (i, amount) in trade.fees.iter().enumerate() {
                    if i != 0 || reduced > 0 {
                        available_after = available_after.checked_add(splits[i].allocate(*amount, false).2).ok_or(Fault::Terms)?;
                    }
                }
                m.fees = m.fees.checked_sub(earn_before).ok_or(Fault::Terms)?;
            }
            realized.payout -= closing + builder_close;
            debit = i128::from(deposit) + i128::from(opening) + i128::from(builder_open) - i128::from(realized.payout);
            require!(debit <= i128::from(u64::MAX), Fault::Terms);
        }
        require!(
            n.quantity == 0 || !n.result(mark, now, m.vault).liquidation,
            Fault::Exit
        );
        require!(debit <= args.max_debit, Fault::Terms);
        m.collateral = m.collateral - before + n.position.margin;
        n.version += 1;
        let change = NetFill {
            market: m.key(),
            owner: self.funds.actor.key(),
            version: n.version,
            reduced,
            added,
            quantity: n.quantity,
            cost: n.cost,
            margin: n.position.margin,
            leverage: n.position.lev,
            long: n.position.long,
            debit,
            entry: n.position.entry,
            accrued: if n.quantity == 0 {
                [0; 4]
            } else {
                n.result(mark, now, m.vault).accrued
            },
            maintenance: n.position.terms.maintenance,
            pnl_remainder: n.pnl_remainder,
        };
        if let Some((market, net)) = snapshot {
            m.set_inner(market);
            n.set_inner(net);
            return Ok(change);
        }
        if n.round != previous_round {
            emit!(PositionRoundStarted { market: m.key(), owner: self.funds.actor.key(), round: n.round });
        }
        let key = n.key();
        let owner = n.position.owner;
        if old_cost == 0 {
            emit!(PositionOpened {
                market: m.key(),
                position: key,
                owner,
                margin: n.position.margin,
                leverage: n.position.lev,
                long: n.position.long,
                entry: n.position.entry,
                limit: if args.limit > 0 {
                    Some(args.limit)
                } else {
                    None
                },
                opened: now,
                rules_version: n.position.rules_version,
                terms: n.position.terms,
                collateral_after: m.collateral
            });
        }
        if n.quantity == 0 {
            emit!(Settled {
                position: key,
                price: mark,
                result: realized.clone()
            });
            emit!(PositionClosed {
                market: m.key(),
                position: key,
                owner,
                executor: owner,
                margin: before,
                mark,
                result: realized.clone(),
                collateral_after: m.collateral,
                vault_after: m.vault,
                fees_after: m.fees
            });
        }
        if debit > 0 {
            self.funds.pull((debit as u64).checked_sub(prepaid).ok_or(Fault::Terms)?)?;
        }
        if debit < 0 {
            self.funds.pay((-debit) as u64)?;
        }
        if let Some((wallet, _)) = builder {
            if builder_cut > 0 {
                let recipient = wallet.key();
                self.funds.pay_to(builder_cut, wallet)?;
                emit!(BuilderPaid { market: self.funds.market.key(), owner: self.funds.actor.key(), recipient, amount: builder_cut });
            }
        }
        if let Some(session) = hooks.filter(|_| !adjust) {
            session.result(&realized,mark);
            let (_, paid) = session.run(&self.funds.market, &mut trade, true, available_after, false)?;
            self.funds.market.fees = self.funds.market.fees.checked_sub(paid).ok_or(Fault::Terms)?;
        }
        self.funds.wallet.reload()?;
        emit!(PositionChange {
            market: change.market,
            position: key,
            owner,
            actor: owner,
            wallet: self.funds.wallet.key(),
            closing: change.quantity == 0,
            long: change.long,
            entry: if reduced > 0 { old_entry } else { change.entry },
            exit_price: if reduced > 0 { mark } else { 0 },
            notional_before: old_cost,
            notional_after: change.cost,
            loss: realized.loss,
            magnitude: realized.magnitude,
            before_balances,
            after_balances: Balances::read(&self.funds)
        });
        emit!(change.clone());
        Ok(change)
    }
}

// One-time initialization for pre-round accounts, without changing funds or position state.
#[derive(Accounts)]
pub struct InitializePositionRound<'info> {
    pub market: Account<'info, Market>,
    #[account(mut, seeds=[b"net", market.key().as_ref(), net.position.owner.as_ref()], bump,
        constraint=net.position.market==market.key(), constraint=net.quantity>0)]
    pub net: Account<'info, NetPosition>,
}

#[derive(Accounts)]
pub struct NetPreview<'info> {
    pub market: Account<'info, Market>,
    #[account(constraint=net.position.market==market.key() && net.quantity>0)]
    pub net: Account<'info, NetPosition>,
}
#[derive(Accounts)]
pub struct NetLiquidate<'info> {
    pub funds: Funds<'info>,
    #[account(mut,constraint=net.position.market==funds.market.key() && net.quantity>0)]
    pub net: Account<'info, NetPosition>,
}

#[derive(Accounts)]
pub struct IndexLegacy<'info> {
    #[account(mut)]
    pub market: Account<'info, Market>,
    #[account(mut,has_one=market)]
    pub position: Account<'info, Position>,
    #[account(init_if_needed,payer=payer,space=210,seeds=[b"net",market.key().as_ref(),position.owner.as_ref()],bump)]
    pub net: Account<'info, NetPosition>,
    #[account(mut)]
    pub payer: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[cfg(test)]
mod trading_fee_tests {
    use super::*;

    #[test]
    fn fees_round_down_in_quote_units() {
        let mark = 2 * 10u128.pow(18);
        assert_eq!(execution_fee(100 * 10u128.pow(12), mark, 100).unwrap(), 2);
        assert_eq!(execution_fee(49 * 10u128.pow(12), mark, 100).unwrap(), 0);
        assert_eq!(execution_fee(u128::MAX, mark, 0).unwrap(), 0);
    }
}
