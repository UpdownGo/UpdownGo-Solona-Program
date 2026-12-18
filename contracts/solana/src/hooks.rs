//! Opt-in market binding. The published plan is immutable and hash-pinned by governance.
use super::*;
use atomic_hook_interface::v2::{self, codes, ContextV2, Decision};
use std::cell::Cell;
mod reward_init;
#[derive(Clone, Copy, Default)]
struct Facts {
    risk: u8,
    has_shares: bool,
    mark: u128,
    round: u64,
    liquidation: bool,
    profit: u64,
}
#[event]
pub struct HookPaymentV2 {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub revision: u64,
    pub post: bool,
    pub kind: u8,
    pub requested: u64,
    pub actual: u64,
    pub reason: u8,
}

#[event]
pub struct HookDistributionV2 {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub revision: u64,
    pub post: bool,
    pub kind: u8,
    pub requested: u64,
    pub actual: u64,
    pub unpaid: u64,
    pub reason: u8,
}

#[event]
#[derive(Default)]
pub struct HookEventV3 {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub hook: Pubkey,
    pub revision: u64,
    pub post: bool,
    pub family: u8,
    pub kind: u16,
    pub schema: u16,
    pub status: u8,
    pub reason: u16,
    pub detail_code: u32,
    pub asset: Pubkey,
    pub pool: Pubkey,
    pub requested: u64,
    pub actual: u64,
    pub unpaid: u64,
    pub payload: Vec<u8>,
}

mod reason {
    pub const PAID: u8 = super::codes::REASON_PAID as u8;
    pub const BALANCE: u8 = super::codes::REASON_BALANCE as u8;
    pub const MISSING: u8 = super::codes::REASON_MISSING as u8;
    pub const FROZEN: u8 = super::codes::REASON_FROZEN as u8;
    pub const LIMIT: u8 = super::codes::REASON_LIMIT as u8;
    pub const ZERO: u8 = super::codes::REASON_ZERO as u8;
    pub const INVALID: u8 = super::codes::REASON_INVALID as u8;
    pub const RENT: u8 = super::codes::REASON_RENT as u8;
    pub const CAPACITY: u8 = super::codes::REASON_CAPACITY as u8;
}

use anchor_lang::solana_program::{
    hash::hash,
    instruction::{AccountMeta, Instruction},
    program::{get_return_data, invoke, invoke_signed},
};
use atomic_hook_interface::{read, wallet, Command, CreditRoute, Plan, Policy, Pool, Role, Trade};
const START: usize = fees::MARKET_BASE + fees::ITEM_BYTES + 33;
pub(crate) const SIZE: usize = START + 65;

#[derive(Accounts)]
pub struct BindHooks<'info> {
    #[account(mut)]
    pub signer: Signer<'info>,
    #[account(mut)]
    pub market: Account<'info, Market>,
    /// CHECK: Governance pins the complete configuration after structural validation.
    pub config: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
    pub registry: Option<Account<'info, Registry>>,
    pub membership: Option<Account<'info, Membership>>,
}
#[event]
pub struct HooksBoundV1 {
    pub market: Pubkey,
    pub config: Pubkey,
    pub revision: u64,
}
#[event]
pub struct HookOutcomeV1 {
    pub market: Pubkey,
    pub user: Pubkey,
    pub revision: u64,
    pub post: bool,
    pub kind: u8,
    pub amount: u64,
    pub skipped: bool,
}
pub fn bind(a: &mut BindHooks, enabled: bool) -> Result<()> {
    let m = &a.market;
    if m.managed {
        let registry = a.registry.as_ref().ok_or(Fault::Denied)?;
        let member = a.membership.as_ref().ok_or(Fault::Denied)?;
        require!(
            member.market == m.key()
                && member.registry == registry.key()
                && registry.governor == a.signer.key()
                && member.key()
                    == Pubkey::find_program_address(&[b"membership", m.key().as_ref()], &crate::ID)
                        .0,
            Fault::Denied
        );
    } else {
        require_keys_eq!(m.admin, a.signer.key(), Fault::Denied);
    }
    let info = m.to_account_info();
    let mut tail = [0u8; 65];
    let mut revision = 0;
    let mut sync = None;
    if enabled {
        let (plan, v2) = v2::config(&a.config)?;
        if let Some(r) = v2 {
            require_keys_eq!(r.core, crate::ID, Fault::Denied);
        }
        require!(plan.market == m.key() && plan.valid(), Fault::Terms);
        revision = plan.revision;
        sync = plan.sync;
        let key = Pubkey::find_program_address(
            &[
                b"plan",
                m.key().as_ref(),
                a.signer.key().as_ref(),
                &revision.to_le_bytes(),
            ],
            a.config.owner,
        )
        .0;
        require_keys_eq!(key, a.config.key(), Fault::Denied);
        tail[0] = 1;
        if let Some(r) = v2 {
            tail[0] |= 8 | (r.guard_mask << 4);
            if r.guard_mask & 3 != 0 {
                tail[0] |= 2;
            }
        } else if plan.before.iter().any(|s| s.role == Role::Guard) {
            tail[0] |= 2;
        }
        if plan
            .before
            .iter()
            .chain(plan.after.iter())
            .any(|s| s.role == Role::Extension && s.policy == Policy::Required)
        {
            tail[0] |= 4;
        }
        tail[1..33].copy_from_slice(a.config.key().as_ref());
        tail[33..].copy_from_slice(hash(&a.config.try_borrow_data()?).as_ref());
    }
    let old = info.data_len();
    require!(
        old == fees::MARKET_BASE || old == START - 33 || old == START || old == SIZE,
        Fault::Terms
    );
    if old != SIZE {
        require!(enabled, Fault::Terms);
        let rent = Rent::get()?
            .minimum_balance(SIZE)
            .saturating_sub(info.lamports());
        if rent > 0 {
            anchor_lang::system_program::transfer(
                CpiContext::new(
                    a.system_program.to_account_info(),
                    anchor_lang::system_program::Transfer {
                        from: a.signer.to_account_info(),
                        to: info.clone(),
                    },
                ),
                rent,
            )?;
        }
        info.resize(SIZE)?;
        if old == fees::MARKET_BASE {
            let mut items = ItemSplits {
                version: 1,
                ..ItemSplits::default()
            };
            if m.split_override {
                items.mask = 7;
                items.splits = [m.fee_split; 3];
            }
            items.serialize(&mut &mut info.try_borrow_mut_data()?[old..START])?;
        }
    }
    info.try_borrow_mut_data()?[START..].copy_from_slice(&tail);
    if let Some(rules) = sync {
        let mut items = ItemSplits::read(&info.try_borrow_data()?, fees::MARKET_BASE)?;
        items.mask = 7;
        items.revision = items.revision.checked_add(1).ok_or(Fault::Terms)?;
        for (i, [vault, stake, platform]) in rules.splits.into_iter().enumerate() {
            let split = FeeSplit {
                vault,
                stake,
                platform,
            };
            split.validate()?;
            items.splits[i] = split;
            emit!(ItemFeeSplitChanged {
                account: m.key(),
                item: i as u8,
                overridden: true,
                split,
                revision: items.revision
            });
        }
        items.serialize(&mut &mut info.try_borrow_mut_data()?[fees::MARKET_BASE..])?;
        a.market.open_bps = rules.open_bps;
        a.market.close_bps = rules.close_bps;
    }
    emit!(HooksBoundV1 {
        market: a.market.key(),
        config: if enabled {
            a.config.key()
        } else {
            Pubkey::default()
        },
        revision
    });
    Ok(())
}
pub fn legacy(m: &Account<Market>, user: Pubkey, risk: u8) -> Result<()> {
    let a = m.to_account_info();
    if a.data_len() != SIZE {
        return Ok(());
    }
    let flag = a.try_borrow_data()?[START];
    let guarded = if flag & 8 != 0 {
        (flag >> 4) & risk != 0
    } else {
        risk != 0 && flag & 2 != 0
    };
    require!(flag & 4 == 0 && !guarded, Fault::Denied);
    if flag != 0 {
        emit!(HookOutcomeV1 {
            market: m.key(),
            user,
            revision: 0,
            post: false,
            kind: 0,
            amount: 0,
            skipped: true
        });
    }
    Ok(())
}

pub struct Session<'a, 'i> {
    pub plan: Plan,
    pub strict: bool,
    pub rules: Option<v2::Rules>,
    facts: Cell<Facts>,
    accounts: &'a [AccountInfo<'i>],
    authority: Pubkey,
    bump: u8,
    token: AccountInfo<'i>,
    custody: AccountInfo<'i>,
    market: AccountInfo<'i>,
    actor: AccountInfo<'i>,
    source: AccountInfo<'i>,
}
impl<'a, 'i> Session<'a, 'i> {
    pub fn new(f: &Funds<'i>, accounts: &'a [AccountInfo<'i>], strict: bool) -> Result<Self> {
        Self::from_parts(
            f.market.to_account_info(),
            f.token_program.to_account_info(),
            f.custody.to_account_info(),
            f.actor.to_account_info(),
            f.wallet.to_account_info(),
            accounts,
            strict,
        )
    }
    pub fn from_parts(
        market: AccountInfo<'i>,
        token: AccountInfo<'i>,
        custody: AccountInfo<'i>,
        actor: AccountInfo<'i>,
        source: AccountInfo<'i>,
        accounts: &'a [AccountInfo<'i>],
        strict: bool,
    ) -> Result<Self> {
        let cfg = accounts.first().ok_or(Fault::Terms)?;
        {
            let bytes = market.try_borrow_data()?;
            require!(
                bytes.len() == SIZE
                    && bytes[START] & 1 == 1
                    && &bytes[START + 1..START + 33] == cfg.key.as_ref()
                    && &bytes[START + 33..] == hash(&cfg.try_borrow_data()?).as_ref(),
                Fault::Denied
            );
        }
        let (plan, rules) = v2::config(cfg)?;
        if let Some(r) = rules {
            require_keys_eq!(r.core, crate::ID, Fault::Denied);
        }
        require!(plan.market == market.key() && plan.valid(), Fault::Terms);
        let (authority, bump) =
            Pubkey::find_program_address(&[b"hooks", market.key.as_ref()], &crate::ID);
        Ok(Self {
            plan,
            strict,
            rules,
            facts: Cell::default(),
            accounts,
            authority,
            bump,
            token,
            custody,
            market,
            actor,
            source,
        })
    }
    pub fn adjustment(
        &self,
        m: &Account<Market>,
        accounts: &[AccountInfo],
        risk: u8,
        mark: u128,
        round: u64,
        trade: &mut Trade,
        preview: bool,
    ) -> Result<()> {
        self.facts(m, accounts, risk, mark, round)?;
        self.run(m, trade, false, 0, preview)?;
        Ok(())
    }
    pub fn facts(
        &self,
        m: &Account<Market>,
        accounts: &[AccountInfo],
        risk: u8,
        mark: u128,
        round: u64,
    ) -> Result<()> {
        if self.rules.is_none() {
            return Ok(());
        }
        let rules = self.plan.sync.as_ref().ok_or(Fault::Terms)?;
        let (effective, rest) = fees::resolve(m, accounts)?;
        require!(
            rules.open_bps == m.open_bps
                && rules.close_bps == m.close_bps
                && effective
                    .iter()
                    .enumerate()
                    .all(|(i, s)| rules.splits[i] == [s.vault, s.stake, s.platform]),
            Fault::Terms
        );
        let has_shares = if m.stake_enabled && risk < 4 {
            let a = rest.first().ok_or(Fault::Terms)?;
            require_keys_eq!(*a.owner, crate::ID, Fault::Denied);
            StakePool::try_deserialize(&mut &a.try_borrow_data()?[..])?.shares != [0; 4]
        } else {
            false
        };
        self.facts.set(Facts {
            risk,
            has_shares,
            mark,
            round,
            ..Default::default()
        });
        Ok(())
    }
    pub fn result(&self, r: &Settlement, mark: u128) {
        self.facts.set(Facts {
            liquidation: r.liquidation,
            profit: r.paid,
            mark,
            ..self.facts.get()
        });
    }
    fn envelope(&self, d: &Trade, post: bool, hook: Pubkey, family: u8, kind: u16) -> HookEventV3 {
        HookEventV3 {
            market: self.market.key(),
            owner: d.owner,
            hook,
            revision: self.plan.revision,
            post,
            family,
            kind,
            schema: 1,
            ..Default::default()
        }
    }

    #[inline(never)]
    fn execution(&self, d: &Trade, post: bool, hook: Pubkey, kind: u16, status: u8, reason: u16) {
        emit!(HookEventV3 {
            status,
            reason,
            ..self.envelope(d, post, hook, codes::FAMILY_EXECUTION, kind)
        });
    }

    #[inline(never)]
    fn extension(
        &self,
        d: &Trade,
        post: bool,
        hook: Pubkey,
        data: &[u8],
        preview: bool,
    ) -> Result<()> {
        let n = v2::notice(data)?;
        if !preview {
            emit!(HookEventV3 {
                schema: n.schema,
                status: n.status,
                reason: n.reason,
                detail_code: n.detail,
                payload: n.payload.to_vec(),
                ..self.envelope(d, post, hook, codes::FAMILY_EXTENSION, n.kind)
            });
        }
        Ok(())
    }

    #[inline(never)]
    fn payment(&self, d: &Trade, post: bool, kind: u8, requested: u64, actual: u64, reason: u8) {
        let (role, pool, asset) = if kind == 2 {
            (
                Role::Fee,
                self.plan.earn_state,
                wallet(&self.custody).map(|a| a.mint).unwrap_or_default(),
            )
        } else {
            let pool = self.plan.pool_state;
            let asset = self
                .get(pool)
                .filter(|a| a.owner == &self.plan.pool_program)
                .and_then(|a| read::<Pool>(&a, 2).ok())
                .and_then(|p| self.get(p.principal))
                .and_then(|a| wallet(&a).ok())
                .map(|w| w.mint)
                .unwrap_or_default();
            (Role::Reward, pool, asset)
        };
        let queue = if post {
            &self.plan.after
        } else {
            &self.plan.before
        };
        let hook = queue
            .iter()
            .find(|s| s.role == role)
            .map(|s| s.program)
            .unwrap_or_default();
        let status = if actual == 0 {
            if matches!(
                u16::from(reason),
                codes::REASON_TRANSFER | codes::REASON_HOOK
            ) {
                codes::STATUS_FAILED
            } else {
                codes::STATUS_SKIPPED
            }
        } else if actual < requested {
            codes::STATUS_PARTIAL
        } else {
            codes::STATUS_SUCCESS
        };
        emit!(HookEventV3 {
            status,
            reason: reason.into(),
            pool,
            asset,
            requested,
            actual,
            unpaid: requested - actual,
            ..self.envelope(d, post, hook, codes::FAMILY_DISTRIBUTION, kind.into())
        });
        emit!(HookDistributionV2 {
            market: self.market.key(),
            owner: d.owner,
            revision: self.plan.revision,
            post,
            kind,
            requested,
            actual,
            unpaid: requested - actual,
            reason
        });
        // Preserve the coarse reason codes of the original payment event.
        let reason = if actual > 0 {
            0
        } else if requested > 0 {
            1
        } else if reason == reason::MISSING || reason == reason::INVALID {
            2
        } else {
            6
        };
        emit!(HookPaymentV2 {
            market: self.market.key(),
            owner: d.owner,
            revision: self.plan.revision,
            post,
            kind,
            requested,
            actual,
            reason
        });
    }
    #[inline(never)]
    fn call_v2(
        &self,
        role: Role,
        program: AccountInfo<'i>,
        d: &Trade,
        post: bool,
        preview: bool,
    ) -> Result<u64> {
        let f = self.facts.get();
        let ctx = ContextV2 {
            revision: self.plan.revision,
            post,
            risk: f.risk,
            actor: self.actor.key(),
            trade: d.clone(),
            has_shares: f.has_shares,
            liquidation: f.liquidation,
            mark: f.mark,
            round: f.round,
            profit: f.profit,
        };
        let cfg = &self.accounts[0];
        let mut infos = vec![cfg.clone()];
        let mut metas = vec![AccountMeta::new_readonly(cfg.key(), false)];
        let mut record = None;
        if role == Role::Reward {
            if preview {
                return Ok(0);
            }
            let key = v2::stats_key(program.key, &crate::ID, self.market.key, &d.owner).0;
            let (auth, bump) = Pubkey::find_program_address(
                &[
                    b"reward-state",
                    self.market.key.as_ref(),
                    program.key.as_ref(),
                ],
                &crate::ID,
            );
            let Some((state, signer)) = self.get(key).zip(self.get(auth)) else {
                self.payment(d, true, 3, 0, 0, 2);
                return Ok(0);
            };
            if state.owner == &System::id()
                && state.is_writable
                && state.data_is_empty()
                && !state.executable
            {
                let status = self.init_stats(d.owner, &program, &state, &signer, bump)?;
                if status != reason::PAID {
                    self.payment(d, true, 3, 0, 0, status);
                    return Ok(0);
                }
            }
            if state.owner != program.key
                || !state.is_writable
                || read::<v2::Stats>(&state, v2::STATS).is_err()
            {
                self.payment(
                    d,
                    true,
                    3,
                    0,
                    0,
                    if state.data_is_empty() {
                        reason::MISSING
                    } else {
                        reason::INVALID
                    },
                );
                return Ok(0);
            }
            infos.push(state);
            metas.push(AccountMeta::new_readonly(key, false));
            record = Some((signer, bump));
        }
        infos.push(program.clone());
        let mut ix = Instruction {
            program_id: program.key(),
            accounts: metas,
            data: Command::RunV2(role, ctx.clone()).try_to_vec()?,
        };
        invoke(&ix, &infos)?;
        // Only failures decoding an optional quote can be skipped. Never
        // swallow a CPI error, a bad payment delta, or a failed state write.
        let decoded = get_return_data().and_then(|(producer, data)| {
            if producer != program.key() || data.len() > 768 {
                return None;
            }
            let mut tail = data.as_slice();
            let (version, revision, phase, result) =
                <(u8, u64, bool, Decision)>::deserialize(&mut tail).ok()?;
            if version != 2
                || revision != ctx.revision
                || phase != post
                || (role == Role::Reward && !matches!(result, Decision::Reward(_)))
            {
                return None;
            }
            if !tail.is_empty() {
                self.extension(d, post, program.key(), tail, preview).ok()?;
            }
            Some(result)
        });
        let Some(result) = decoded else {
            require!(role == Role::Reward, Fault::Terms);
            self.payment(d, post, 3, 0, 0, codes::REASON_HOOK as u8);
            return Ok(0);
        };
        match (role, result) {
            (Role::Guard, Decision::Guard(denied)) => Ok(denied as u64),
            (Role::Fee, Decision::Fees(items)) => {
                let rules = self.plan.sync.as_ref().ok_or(Fault::Terms)?;
                let mut earn = 0u64;
                for (i, a) in items.iter().enumerate() {
                    let gross = if post == (i != 0 || d.reduced != 0) {
                        d.fees[i]
                    } else {
                        0
                    };
                    let [vault, stake, platform] = rules.splits[i];
                    let expected = FeeSplit {
                        vault,
                        stake,
                        platform,
                    }
                    .allocate(gross, f.has_shares);
                    require!(
                        a.gross == gross
                            && (
                                a.vault,
                                a.stake,
                                a.platform.checked_add(a.earn).ok_or(Fault::Terms)?
                            ) == expected
                            && a.earn
                                <= atomic_hook_interface::bps(
                                    gross.into(),
                                    self.plan.earn_bps[i].into()
                                )?,
                        Fault::Terms
                    );
                    earn = earn.checked_add(a.earn).ok_or(Fault::Terms)?;
                }
                Ok(earn)
            }
            (Role::Reward, Decision::Reward(n)) => {
                let (signer, bump) = record.ok_or(Fault::Terms)?;
                let limits = self.rules.ok_or(Fault::Terms)?;
                let stats: v2::Stats = read(&infos[1], v2::STATS)?;
                let spent = if Clock::get()?.unix_timestamp.div_euclid(86400) > stats.day {
                    0
                } else {
                    stats.paid_today
                };
                require!(
                    n <= limits.payment_cap && n <= limits.daily_cap.saturating_sub(spent),
                    Fault::Terms
                );
                let (actual, reason) = if n > 0 {
                    self.reward(d.owner, n)?
                } else if limits.payment_cap == 0 || spent >= limits.daily_cap {
                    (0, reason::LIMIT)
                } else {
                    (0, reason::ZERO)
                };
                ix.accounts[1].is_writable = true;
                ix.accounts
                    .push(AccountMeta::new_readonly(signer.key(), true));
                infos.push(signer);
                ix.data = Command::Record(ctx, actual).try_to_vec()?;
                invoke_signed(
                    &ix,
                    &infos,
                    &[&[
                        b"reward-state",
                        self.market.key.as_ref(),
                        program.key.as_ref(),
                        &[bump],
                    ]],
                )?;
                self.outcome(d, true, 3, n, actual == 0);
                self.payment(d, true, 3, n, actual, reason);
                Ok(0)
            }
            _ => err!(Fault::Terms),
        }
    }
    fn get(&self, key: Pubkey) -> Option<AccountInfo<'i>> {
        self.accounts.iter().find(|a| a.key() == key).cloned()
    }
    fn outcome(&self, d: &Trade, post: bool, kind: u8, amount: u64, skipped: bool) {
        emit!(HookOutcomeV1 {
            market: self.market.key(),
            user: d.owner,
            revision: self.plan.revision,
            post,
            kind,
            amount,
            skipped
        });
    }
    fn signed(
        &self,
        program: AccountInfo<'i>,
        state: AccountInfo<'i>,
        mut extra: Vec<AccountInfo<'i>>,
        cmd: Command,
    ) -> Result<()> {
        let auth = self.get(self.authority).ok_or(Fault::Denied)?;
        let mut metas = vec![
            AccountMeta {
                pubkey: state.key(),
                is_writable: matches!(cmd, Command::Notify(..)),
                is_signer: false,
            },
            AccountMeta::new_readonly(self.authority, true),
        ];
        for (i, a) in extra.iter().enumerate() {
            metas.push(AccountMeta {
                pubkey: a.key(),
                is_signer: false,
                is_writable: matches!(cmd, Command::Pay(..)) && i < 2,
            });
        }
        extra.push(auth);
        extra.push(state);
        extra.push(program.clone());
        invoke_signed(
            &Instruction {
                program_id: program.key(),
                accounts: metas,
                data: cmd.try_to_vec()?,
            },
            &extra,
            &[&[b"hooks", self.market.key.as_ref(), &[self.bump]]],
        )?;
        Ok(())
    }
    #[inline(never)]
    fn distribute_fee(&self, m: &Market, n: u64) -> Result<u8> {
        let p = &self.plan;
        let (Some(program), Some(state), Some(authority)) = (
            self.get(p.earn_program),
            self.get(p.earn_state),
            self.get(self.authority),
        ) else {
            return Ok(reason::MISSING);
        };
        if !program.executable || !state.is_writable || state.owner != program.key {
            return Ok(reason::INVALID);
        }
        // Frozen V1 Earn binaries predate QuoteCredit. Keep their original
        // read-only route for V1 market pools only, never for platform Earn.
        let legacy = self.rules.is_none() && state.try_borrow_data()?.first() == Some(&2);
        let route = if legacy {
            let Ok(pool) = read::<Pool>(&state, 2) else {
                return Ok(reason::INVALID);
            };
            if pool.core_authority != self.authority {
                return Ok(reason::INVALID);
            }
            if pool.total == 0 {
                return Ok(codes::REASON_NO_STAKE as u8);
            }
            let Some((i, asset)) = pool
                .assets
                .iter()
                .enumerate()
                .find(|(_, a)| a.mint == m.quote)
            else {
                return Ok(codes::REASON_ASSET as u8);
            };
            if !pool.can_credit(i, n) {
                return Ok(reason::CAPACITY);
            }
            CreditRoute {
                reason: reason::PAID,
                destination: asset.vault,
                route: i as u8,
                minimum_balance: asset.reserve,
            }
        } else {
            // No signer or writable account crosses the receiver quote boundary.
            let query = Instruction {
                program_id: program.key(),
                accounts: vec![
                    AccountMeta::new_readonly(state.key(), false),
                    AccountMeta::new_readonly(self.market.key(), false),
                    AccountMeta::new_readonly(authority.key(), false),
                ],
                data: Command::QuoteCredit(m.quote, n).try_to_vec()?,
            };
            invoke(
                &query,
                &[
                    state.clone(),
                    self.market.clone(),
                    authority,
                    program.clone(),
                ],
            )?;
            let Some((producer, bytes)) = get_return_data() else {
                return Ok(reason::INVALID);
            };
            if producer != program.key() {
                return Ok(reason::INVALID);
            }
            let Ok(route) = CreditRoute::try_from_slice(&bytes) else {
                return Ok(reason::INVALID);
            };
            route
        };
        if route.reason != reason::PAID {
            return Ok(route.reason);
        }
        let Some(dest) = self.get(route.destination) else {
            return Ok(reason::MISSING);
        };
        let Ok(w) = wallet(&dest) else {
            return Ok(reason::INVALID);
        };
        let Ok(source) = wallet(&self.custody) else {
            return Ok(reason::INVALID);
        };
        if w.is_frozen() || source.is_frozen() {
            return Ok(reason::FROZEN);
        }
        if source.amount < n {
            return Ok(reason::BALANCE);
        }
        if !dest.is_writable
            || w.mint != m.quote
            || w.owner
                != Pubkey::find_program_address(&[b"vault", state.key.as_ref()], program.key).0
            || w.amount < route.minimum_balance
        {
            return Ok(reason::INVALID);
        }
        if w.amount.checked_add(n).is_none() {
            return Ok(reason::CAPACITY);
        }
        let seeds: &[&[u8]] = &[
            b"market",
            m.admin.as_ref(),
            m.base.as_ref(),
            m.quote.as_ref(),
            &[m.bump],
        ];
        token::transfer(
            CpiContext::new_with_signer(
                self.token.clone(),
                Transfer {
                    from: self.custody.clone(),
                    to: dest.clone(),
                    authority: self.market.clone(),
                },
                &[seeds],
            ),
            n,
        )?;
        self.signed(
            program,
            state,
            if legacy {
                vec![dest]
            } else {
                vec![dest, self.market.clone()]
            },
            Command::Notify(route.route, n),
        )?;
        Ok(reason::PAID)
    }
    fn reward(&self, owner: Pubkey, n: u64) -> Result<(u64, u8)> {
        let p = &self.plan;
        let (Some(program), Some(state), Some(_)) = (
            self.get(p.pool_program),
            self.get(p.pool_state),
            self.get(self.authority),
        ) else {
            return Ok((0, reason::MISSING));
        };
        if !program.executable || state.owner != program.key {
            return Ok((0, reason::INVALID));
        }
        let Ok(pool) = read::<Pool>(&state, 2) else {
            return Ok((0, reason::INVALID));
        };
        if pool.core_authority != self.authority || !pool.assets.is_empty() {
            return Ok((0, reason::INVALID));
        }
        let authority =
            Pubkey::find_program_address(&[b"vault", state.key.as_ref()], program.key).0;
        let (Some(vault), Some(signer)) = (self.get(pool.principal), self.get(authority)) else {
            return Ok((0, reason::MISSING));
        };
        let Ok(v) = wallet(&vault) else {
            return Ok((0, reason::INVALID));
        };
        if !vault.is_writable || v.owner != authority {
            return Ok((0, reason::INVALID));
        }
        if v.is_frozen() {
            return Ok((0, reason::FROZEN));
        }
        let amount = v.amount.min(n);
        if amount == 0 || (amount < n && self.rules.is_none()) {
            return Ok((0, reason::BALANCE));
        }
        let status = self.init_reward_ata(owner, v.mint)?;
        if status != reason::PAID {
            return Ok((0, status));
        }
        let mut before = 0;
        let mut failure = reason::MISSING;
        let Some(user) = self.accounts.iter().find(|a| {
            let Ok(w) = wallet(a) else { return false };
            if w.owner != owner || w.mint != v.mint {
                return false;
            }
            if w.is_frozen() {
                failure = reason::FROZEN;
                return false;
            }
            if !a.is_writable || a.key() == vault.key() || w.amount.checked_add(amount).is_none() {
                failure = reason::INVALID;
                return false;
            }
            before = w.amount;
            true
        }) else {
            return Ok((0, failure));
        };
        self.signed(
            program,
            state,
            vec![vault.clone(), user.clone(), signer, self.token.clone()],
            Command::Pay(amount, owner),
        )?;
        if self.rules.is_some() {
            require!(
                wallet(&vault)?.amount == v.amount - amount
                    && wallet(user)?.amount == before + amount,
                Fault::Terms
            );
        }
        Ok((
            amount,
            if amount < n {
                reason::BALANCE
            } else {
                reason::PAID
            },
        ))
    }
    #[inline(never)]
    pub fn run(
        &self,
        m: &Market,
        d: &mut Trade,
        post: bool,
        available: u64,
        preview: bool,
    ) -> Result<(u64, u64)> {
        let mut prepaid = 0;
        let mut paid = 0;
        for s in if post {
            &self.plan.after
        } else {
            &self.plan.before
        } {
            if self.rules.is_some() && self.facts.get().risk >= 4 && s.role != Role::Guard {
                continue;
            }
            if s.role == Role::Guard && d.added == 0 && self.facts.get().risk < 4 {
                continue;
            }
            if s.role == Role::Guard
                && self
                    .rules
                    .is_some_and(|r| r.guard_mask & self.facts.get().risk == 0)
            {
                continue;
            }
            let Some(program) = self.get(s.program).filter(|a| a.executable) else {
                require!(s.policy == Policy::Optional, Fault::Denied);
                if self.rules.is_some() && s.role == Role::Reward && !preview {
                    self.payment(d, post, 3, 0, 0, reason::MISSING);
                }
                if self.rules.is_some() && s.role == Role::Extension && !preview {
                    self.execution(d, post, s.program, 4, 2, 2);
                }
                self.outcome(d, post, 1, 0, true);
                continue;
            };
            let n = if self.rules.is_some() && s.role != Role::Extension {
                self.call_v2(s.role, program, d, post, preview)?
            } else {
                let cfg = &self.accounts[0];
                invoke(
                    &Instruction {
                        program_id: s.program,
                        accounts: vec![AccountMeta::new_readonly(cfg.key(), false)],
                        data: Command::Run(s.role, post, d.clone()).try_to_vec()?,
                    },
                    &[cfg.clone(), program],
                )?;
                let is_v2 = self.rules.is_some();
                let response = get_return_data().and_then(|(producer, data)| {
                    if producer != s.program || data.len() < 8 {
                        return None;
                    }
                    if data.len() > 8 {
                        if !is_v2 {
                            return None;
                        }
                        self.extension(d, post, s.program, &data[8..], preview)
                            .ok()?;
                    } else if is_v2 && !preview {
                        self.execution(
                            d,
                            post,
                            s.program,
                            codes::KIND_PLUGIN,
                            codes::STATUS_SUCCESS,
                            0,
                        );
                    }
                    Some(u64::from_le_bytes(data[..8].try_into().ok()?))
                });
                let Some(value) = response else {
                    require!(is_v2 && s.policy == Policy::Optional, Fault::Terms);
                    if !preview {
                        self.execution(
                            d,
                            post,
                            s.program,
                            codes::KIND_PLUGIN,
                            codes::STATUS_FAILED,
                            codes::REASON_HOOK,
                        );
                    }
                    continue;
                };
                value
            };
            if self.rules.is_some() && s.role == Role::Guard && !preview {
                self.execution(
                    d,
                    post,
                    s.program,
                    codes::KIND_GUARD,
                    if n == 0 {
                        codes::STATUS_SUCCESS
                    } else {
                        codes::STATUS_REJECTED
                    },
                    if n == 0 { 0 } else { codes::REASON_RISK },
                );
            }
            match s.role {
                Role::Guard if n != 0 => {
                    require!(!self.strict && d.reduced > 0, Fault::Denied);
                    d.added = 0;
                    d.fees[0] = 0;
                }
                Role::Fee if !preview => {
                    require!(post || d.reduced == 0 || n == 0, Fault::Terms);
                    if !post && d.reduced == 0 && d.fees[0] > 0 {
                        prepaid = d.fees[0];
                        token::transfer(
                            CpiContext::new(
                                self.token.clone(),
                                Transfer {
                                    from: self.source.clone(),
                                    to: self.custody.clone(),
                                    authority: self.actor.clone(),
                                },
                            ),
                            prepaid,
                        )?;
                    }
                    if n > 0 {
                        let amount = if self.rules.is_some() {
                            n.min(available)
                        } else {
                            n
                        };
                        let mut reason = if amount > 0 && amount <= available {
                            self.distribute_fee(m, amount)?
                        } else {
                            reason::BALANCE
                        };
                        if reason == reason::PAID {
                            paid = amount;
                            if paid < n {
                                reason = reason::BALANCE;
                            }
                        }
                        self.outcome(d, post, 2, n, paid == 0);
                        if self.rules.is_some() {
                            self.payment(d, post, 2, n, paid, reason);
                        }
                    }
                }
                Role::Reward if self.rules.is_none() && !preview && n > 0 => {
                    let ok = self.reward(d.owner, n)?.0 == n;
                    self.outcome(d, post, 3, n, !ok);
                }
                _ => (),
            }
        }
        Ok((prepaid, paid))
    }
}

// Optional v1 suffix starts with the exact config pinned to this market.
pub fn split_suffix<'a, 'i>(
    market: &Account<Market>,
    accounts: &'a [AccountInfo<'i>],
) -> Result<(&'a [AccountInfo<'i>], &'a [AccountInfo<'i>])> {
    let info = market.to_account_info();
    if info.data_len() == SIZE {
        let data = info.try_borrow_data()?;
        if data[START] & 1 != 0 {
            if let Some(index) = accounts
                .iter()
                .position(|a| a.key.as_ref() == &data[START + 1..START + 33])
            {
                return Ok(accounts.split_at(index));
            }
        }
    }
    Ok((accounts, &[]))
}

pub fn settlement_before(
    session: Option<&Session>,
    m: &Account<Market>,
    owner: Pubkey,
    reduced: u128,
) -> Result<atomic_hook_interface::Trade> {
    let mut d = Trade {
        owner,
        reduced,
        ..Trade::default()
    };
    if let Some(s) = session {
        s.run(m, &mut d, false, 0, false)?;
    } else {
        legacy(m, owner, 0)?;
    }
    Ok(d)
}
pub fn settlement_after(
    session: Option<&Session>,
    m: &mut Account<Market>,
    mut d: Trade,
    stake: &[AccountInfo],
    r: &Settlement,
    closing: u64,
    mark: u128,
) -> Result<()> {
    if let Some(s) = session {
        d.volume = netting::narrow(
            math::Wide::from(d.reduced) * math::Wide::from(mark) / math::Wide::from(10u128.pow(30)),
        )?;
        d.fees = [0, closing, r.fee];
        d.loss = r.deposit;
        let splits = fees::resolve(m, stake)?.0;
        let available = splits[1]
            .allocate(closing, false)
            .2
            .checked_add(splits[2].allocate(r.fee, false).2)
            .ok_or(Fault::Terms)?;
        s.result(r, mark);
        let (_, paid) = s.run(m, &mut d, true, available, false)?;
        m.fees = m.fees.checked_sub(paid).ok_or(Fault::Terms)?;
    }
    Ok(())
}
