use anchor_lang::prelude::*;
use anchor_spl::token::{self, Mint, Token, TokenAccount, Transfer};
pub mod hooks;
pub use hooks::*;
pub mod leverage;
pub use leverage::*;
pub mod conditional;
pub use conditional::*;
pub mod fees;
pub use fees::*;
pub mod stake;
pub use stake::*;
pub mod events;
pub use events::*;
pub mod math;
pub mod maintenance;
pub mod maintenance_v2;
pub use maintenance_v2::*;
pub use maintenance::*;
pub mod risk_migration;
pub use risk_migration::*;
pub mod netting;
pub use netting::*;
pub mod prices;
pub mod pump;
pub use pump::*;
pub mod registry;
use math::{Risk, Settlement};
pub use prices::*;
pub use registry::*;
include!(concat!(env!("OUT_DIR"), "/program_id.rs"));

#[program]
pub mod atomic_trade {
    use super::*;
    pub fn migrate_market_pricing<'info>(
        ctx: Context<'_, '_, '_, 'info, MigrateMarketPricing<'info>>,
        legacy_accounts: u8,
    ) -> Result<()> {
        prices::migrate_pricing(ctx.accounts, ctx.remaining_accounts, legacy_accounts)
    }

    pub fn resolve_mark_price_accounts_v1<'info>(
        ctx: Context<'_, '_, '_, 'info, PreviewExternalMark<'info>>,
    ) -> Result<()> {
        registry::resolve_mark_price_accounts(ctx.accounts, ctx.remaining_accounts)
    }

    pub fn preview_external_mark<'info>(
        ctx: Context<'_, '_, '_, 'info, PreviewExternalMark<'info>>,
    ) -> Result<u128> {
        registry::external_mark(&ctx.accounts, ctx.remaining_accounts)
    }

    pub fn configure_price_program(ctx: Context<ConfigurePricing>) -> Result<()> {
        let pricing = &mut ctx.accounts.pricing;
        let previous = pricing.price_program;
        pricing.registry = ctx.accounts.registry.key();
        pricing.price_program = ctx.accounts.price_program.key();
        emit!(RegistryPriceProgramChangedV1 {
            registry: pricing.registry,
            previous,
            current: pricing.price_program,
        });
        Ok(())
    }

    pub fn set_market_leverage_default(ctx: Context<SetLeverageDefault>, leverage: u16) -> Result<()> {
        require!(leverage > 0 && leverage <= ctx.accounts.market.terms.max_lev, Fault::Terms);
        ctx.accounts.config.leverage = leverage;
        emit!(MarketLeverageDefaultSetV1 {market: ctx.accounts.market.key(), leverage});
        Ok(())
    }
    pub fn set_user_leverage_preference(ctx: Context<SetLeveragePreference>, leverage: u16, expected_revision: u64) -> Result<()> {
        let pref = &mut ctx.accounts.preference;
        require!(pref.revision == expected_revision && leverage <= ctx.accounts.market.terms.max_lev, Fault::Terms);
        pref.revision = expected_revision.checked_add(1).ok_or(Fault::Terms)?;
        pref.leverage = leverage;
        emit!(UserLeveragePreferenceSetV1 {market: ctx.accounts.market.key(), owner: ctx.accounts.owner.key(), leverage, revision: pref.revision});
        Ok(())
    }
    pub fn effective_leverage(ctx: Context<ReadLeveragePreference>) -> Result<u16> {
        let config = read_optional::<MarketLeverageDefault>(&ctx.accounts.config)?.map_or(0, |v| v.leverage);
        let user = read_optional::<UserLeveragePreference>(&ctx.accounts.preference)?.map_or(0, |v| v.leverage);
        Ok(resolve_preference(ctx.accounts.market.terms.max_lev, config, user))
    }
    pub fn execute_conditional_tier<'info>(ctx: Context<'_, '_, '_, 'info, ExecuteConditionalTier<'info>>, revision: u64) -> Result<()> {
        conditional::execute(ctx, revision)
    }
    pub fn set_conditional_tier(ctx: Context<SetConditionalTier>, round: u64, id: u64, revision: u64,
        quantity: u128, take_profit: u128, stop_loss: u128, accepts_shares: bool) -> Result<()> {
        conditional::set(ctx, round, id, revision, quantity, take_profit, stop_loss, accepts_shares)
    }
    /// The preceding order and this creation are signed in the same transaction.
    /// Bind its tier to the post-state returned by that order's preview.
    pub fn attach_conditional_tier(mut ctx: Context<SetConditionalTier>, round: u64, id: u64,
        version: u64, remaining: u128, long: bool, added: u128, take_profit: u128,
        stop_loss: u128, accepts_shares: bool) -> Result<()> {
        let net = &ctx.accounts.net;
        require!(net.version == version && net.quantity == remaining && net.position.long == long, Fault::PositionRound);
        use anchor_lang::solana_program::{
            instruction::{get_stack_height, TRANSACTION_LEVEL_STACK_HEIGHT},
            sysvar::instructions::get_instruction_relative,
        };
        require!(get_stack_height() == TRANSACTION_LEVEL_STACK_HEIGHT, Fault::Terms);
        let (instructions, feeds) = ctx.remaining_accounts.split_first().ok_or(Fault::Terms)?;
        let previous = get_instruction_relative(-1, instructions)?;
        require!(previous.program_id == crate::ID
            && (previous.data.starts_with(crate::instruction::SubmitOrder::DISCRIMINATOR)
                || previous.data.starts_with(crate::instruction::SubmitBuilderOrder::DISCRIMINATOR))
            && previous.accounts.get(5).map(|account| account.pubkey) == Some(net.key()), Fault::Terms);
        let order = OrderArgs::deserialize(&mut &previous.data[8..])?;
        // After a reversal only the residual is new. On a same-side add only the order size is new.
        require!(order.buy == long && added == order.quantity.min(remaining), Fault::ReduceOnly);
        ctx.remaining_accounts = feeds;
        conditional::set(ctx, round, id, 0, added, take_profit, stop_loss, accepts_shares)
    }
    pub fn cancel_conditional_tier(ctx: Context<CancelConditionalTier>, revision: u64) -> Result<()> {
        conditional::cancel(ctx, revision)
    }
    pub fn migrate_risk_account(ctx: Context<MigrateRiskAccount>) -> Result<()> {
        risk_migration::migrate(ctx)
    }
    pub fn create(ctx: Context<Create>, base: Pubkey, publisher: Pubkey) -> Result<()> {
        require!(
            base != Pubkey::default() && publisher != Pubkey::default(),
            Fault::Terms
        );
        let m = &mut ctx.accounts.market;
        m.net_ready = true;
        m.admin = ctx.accounts.admin.key();
        m.base = base;
        m.quote = ctx.accounts.mint.key();
        m.publisher = publisher;
        m.custody = ctx.accounts.custody.key();
        m.bump = ctx.bumps.market;
        m.terms = Risk {
            daily: 5,
            maintenance: 200,
            reward: 50,
            max_lev: 10,
        };
        emit!(MarketCreated {
            market: m.key(),
            admin: m.admin,
            base: m.base,
            quote: m.quote,
            custody: m.custody,
            publisher,
            terms: m.terms
        });
        Ok(())
    }
    pub fn preview_order<'info>(ctx: Context<'_, '_, '_, 'info, NetOrder<'info>>, args: OrderArgs, adjust: bool) -> Result<NetFill> {
        ctx.accounts
            .execute(args, adjust, true, None, ctx.remaining_accounts, None, None)
    }
    pub fn bind_hooks(ctx: Context<BindHooks>, enabled: bool) -> Result<()> {
        hooks::bind(ctx.accounts, enabled)
    }

    pub fn submit_hook_order_v2<'info>(
        ctx: Context<'_, '_, '_, 'info, NetOrder<'info>>, args: OrderArgs, round: Option<u64>,
        strict: bool, preview: bool, hook_accounts: u8, revision: u64, digest: [u8;32],
    ) -> Result<NetFill> {
        let count = usize::from(hook_accounts);
        require!(count>0 && count<=ctx.remaining_accounts.len(),Fault::Terms);
        let (accounts,feeds)=ctx.remaining_accounts.split_at(count);
        let session=hooks::Session::new(&ctx.accounts.funds,accounts,strict)?;
        require!(session.rules.is_some() && session.plan.revision==revision &&
            anchor_lang::solana_program::hash::hash(&accounts[0].try_borrow_data()?).to_bytes()==digest, Fault::Denied);
        ctx.accounts.execute_with_hooks(args,false,preview,None,feeds,None,round,Some(&session))
    }

    pub fn submit_hook_order<'info>(
        ctx: Context<'_, '_, '_, 'info, NetOrder<'info>>, args: OrderArgs, round: Option<u64>,
        strict: bool, preview: bool, hook_accounts: u8,
    ) -> Result<NetFill> {
        let count = usize::from(hook_accounts);
        require!(count <= ctx.remaining_accounts.len(), Fault::Terms);
        let (accounts, feeds) = ctx.remaining_accounts.split_at(count);
        let session = hooks::Session::new(&ctx.accounts.funds, accounts, strict)?;
        ctx.accounts.execute_with_hooks(args, false, preview, None, feeds, None, round, Some(&session))
    }

    pub fn submit_order<'info>(ctx: Context<'_, '_, '_, 'info, NetOrder<'info>>, args: OrderArgs) -> Result<NetFill> {
        ctx.accounts
            .execute(args, false, false, None, ctx.remaining_accounts, None, None)
    }
    pub fn submit_builder_order<'info>(
        ctx: Context<'_, '_, '_, 'info, BuilderOrder<'info>>,
        args: OrderArgs,
        fee_tenths_bps: u16,
    ) -> Result<NetFill> {
        let wallet = ctx.accounts.builder_wallet.to_account_info();
        ctx.accounts.order.execute(
            args,
            false,
            false,
            None,
            ctx.remaining_accounts,
            Some((wallet, fee_tenths_bps)),
            None,
        )
    }
    pub fn preview_builder_order<'info>(
        ctx: Context<'_, '_, '_, 'info, BuilderOrder<'info>>,
        args: OrderArgs,
        fee_tenths_bps: u16,
    ) -> Result<NetFill> {
        let wallet = ctx.accounts.builder_wallet.to_account_info();
        ctx.accounts.order.execute(
            args,
            false,
            true,
            None,
            ctx.remaining_accounts,
            Some((wallet, fee_tenths_bps)),
            None,
        )
    }
    pub fn initialize_position_round(ctx: Context<InitializePositionRound>) -> Result<()> {
        require!(ctx.accounts.net.round == 0, Fault::PositionRound);
        ctx.accounts.net.round = 1;
        emit!(PositionRoundStarted { market: ctx.accounts.market.key(), owner: ctx.accounts.net.position.owner, round: 1 });
        Ok(())
    }
    pub fn reduce_order<'info>(ctx: Context<'_, '_, '_, 'info, NetOrder<'info>>, args: OrderArgs, round: u64) -> Result<NetFill> {
        ctx.accounts.execute(args, false, false, None, ctx.remaining_accounts, None, Some(round))
    }
    pub fn preview_reduce_order<'info>(ctx: Context<'_, '_, '_, 'info, NetOrder<'info>>, args: OrderArgs, round: u64) -> Result<NetFill> {
        ctx.accounts.execute(args, false, true, None, ctx.remaining_accounts, None, Some(round))
    }
    pub fn reduce_builder_order<'info>(ctx: Context<'_, '_, '_, 'info, BuilderOrder<'info>>, args: OrderArgs, round: u64, fee_tenths_bps: u16) -> Result<NetFill> {
        let wallet = ctx.accounts.builder_wallet.to_account_info();
        ctx.accounts.order.execute(args, false, false, None, ctx.remaining_accounts, Some((wallet, fee_tenths_bps)), Some(round))
    }
    pub fn preview_reduce_builder_order<'info>(ctx: Context<'_, '_, '_, 'info, BuilderOrder<'info>>, args: OrderArgs, round: u64, fee_tenths_bps: u16) -> Result<NetFill> {
        let wallet = ctx.accounts.builder_wallet.to_account_info();
        ctx.accounts.order.execute(args, false, true, None, ctx.remaining_accounts, Some((wallet, fee_tenths_bps)), Some(round))
    }
    pub fn adjust_leverage<'info>(ctx: Context<'_, '_, '_, 'info, NetOrder<'info>>, args: OrderArgs) -> Result<NetFill> {
        ctx.accounts
            .execute(args, true, false, None, ctx.remaining_accounts, None, None)
    }
    pub fn preview_margin<'info>(ctx: Context<'_, '_, '_, 'info, NetOrder<'info>>, args: OrderArgs, delta: i64) -> Result<NetFill> {
        ctx.accounts
            .execute(args, true, true, Some(delta), ctx.remaining_accounts, None, None)
    }
    pub fn adjust_margin<'info>(ctx: Context<'_, '_, '_, 'info, NetOrder<'info>>, args: OrderArgs, delta: i64) -> Result<NetFill> {
        ctx.accounts
            .execute(args, true, false, Some(delta), ctx.remaining_accounts, None, None)
    }
    pub fn preview_net(ctx: Context<NetPreview>) -> Result<Settlement> {
        let now = Clock::get()?.unix_timestamp;
        let mark = prices::mark(&ctx.accounts.market, ctx.remaining_accounts, now)?;
        let a = ctx.accounts;
        let mut result = a.net.result(mark, now, a.market.vault);
        result.payout -= execution_fee(a.net.quantity, mark, a.market.close_bps)?
            .min(result.payout.into()) as u64;
        Ok(result)
    }
    pub fn liquidate_net<'info>(ctx: Context<'_, '_, '_, 'info, NetLiquidate<'info>>) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;
        let a = ctx.accounts;
        let (remaining, suffix) = hooks::split_suffix(&a.funds.market, ctx.remaining_accounts)?;
        let session = if suffix.is_empty() { None } else { Some(hooks::Session::new(&a.funds, suffix, false)?) };
        let before_balances = Balances::read(&a.funds);
        let m = &mut a.funds.market;
        let (stake_accounts, feeds) = stake::split(m, remaining, false)?;
        let mark = prices::mark(m, feeds, now)?;
        let r = a.net.result(mark, now, m.vault);
        require!(r.liquidation, Fault::Exit);
        if let Some(s)=&session {s.facts(m,stake_accounts,0,mark,a.net.round)?;}
        let trade = hooks::settlement_before(session.as_ref(), m, a.net.position.owner, a.net.quantity)?;
        m.collateral -= a.net.position.margin;
        m.vault += r.deposit;
        m.fees += r.fee;
        stake::book(m, stake_accounts, a.net.position.owner, &r, 0, 0)?;
        hooks::settlement_after(session.as_ref(), m, trade, stake_accounts, &r, 0, mark)?;
        emit!(NetFill {
            market: m.key(),
            owner: a.net.position.owner,
            version: a.net.version + 1,
            reduced: a.net.quantity,
            added: 0,
            quantity: 0,
            cost: 0,
            margin: 0,
            leverage: a.net.position.lev,
            long: a.net.position.long,
            debit: 0,
            entry: a.net.position.entry,
            maintenance: a.net.position.terms.maintenance,
            pnl_remainder: 0,
            accrued: r.accrued
        });
        let old_cost = a.net.cost;
        emit!(Settled {
            position: a.net.key(),
            price: mark,
            result: r.clone()
        });
        emit!(PositionClosed {
            market: m.key(),
            position: a.net.key(),
            owner: a.net.position.owner,
            executor: a.funds.actor.key(),
            margin: a.net.position.margin,
            mark,
            result: r.clone(),
            collateral_after: m.collateral,
            vault_after: m.vault,
            fees_after: m.fees
        });
        a.net.quantity = 0;
        a.net.cost = 0;
        a.net.fee_numerator = 0;
        a.net.pnl_remainder = 0;
        a.net.position.margin = 0;
        a.net.version += 1;
        a.funds.pay(r.reward)?;
        a.funds.wallet.reload()?;
        emit!(PositionChange {
            market: a.funds.market.key(),
            position: a.net.key(),
            owner: a.net.position.owner,
            actor: a.funds.actor.key(),
            wallet: a.funds.wallet.key(),
            closing: true,
            long: a.net.position.long,
            entry: a.net.position.entry,
            exit_price: mark,
            notional_before: old_cost,
            notional_after: 0,
            loss: r.loss,
            magnitude: r.magnitude,
            before_balances,
            after_balances: Balances::read(&a.funds)
        });
        Ok(())
    }
    pub fn index_legacy(ctx: Context<IndexLegacy>) -> Result<()> {
        let a = ctx.accounts;
        require!(!a.market.net_ready && !a.position.indexed, Fault::Denied);
        a.net.legacy_margin += a.position.margin;
        a.market.indexed_margin += a.position.margin;
        a.position.indexed = true;
        a.market.net_ready = a.market.indexed_margin == a.market.collateral;
        Ok(())
    }
    pub fn configure(ctx: Context<Admin>, terms: Risk, paused: bool) -> Result<()> {
        require!(!ctx.accounts.market.managed && terms.valid(), Fault::Terms);
        ctx.accounts.market.terms = terms;
        ctx.accounts.market.paused = paused;
        emit_config(&ctx.accounts.market);
        Ok(())
    }
    pub fn publish(ctx: Context<Publish>, price: u128, time: i64) -> Result<()> {
        require!(prices::routing_registry(&ctx.accounts.market.to_account_info().try_borrow_data()?)?.is_none(), Fault::Price);
        let m = &mut ctx.accounts.market;
        require!(
            !m.external_prices
                && price > 0
                && price < (1u128 << 96)
                && time >= m.updated
                && time <= Clock::get()?.unix_timestamp,
            Fault::Price
        );
        m.price = price;
        m.updated = time;
        emit!(PricePublished {
            market: m.key(),
            publisher: m.publisher,
            price,
            observed_at: time
        });
        Ok(())
    }
    pub fn fund(ctx: Context<Funds>, amount: u64) -> Result<()> {
        require!(amount > 0, Fault::Terms);
        ctx.accounts.pull(amount)?;
        ctx.accounts.market.vault += amount;
        emit!(VaultFunded {
            market: ctx.accounts.market.key(),
            funder: ctx.accounts.actor.key(),
            amount,
            vault_after: ctx.accounts.market.vault
        });
        Ok(())
    }
    pub fn open(ctx: Context<Open>, margin: u64, lev: u16, long: bool) -> Result<()> {
        require!(!ctx.accounts.funds.market.managed, Fault::Denied);
        ctx.accounts
            .enter(margin, lev, long, None, ctx.remaining_accounts)
    }
    pub fn init_registry(ctx: Context<InitRegistry>, treasury: Pubkey) -> Result<()> {
        require!(treasury != Pubkey::default(), Fault::Denied);
        ctx.accounts.registry.governor = ctx.accounts.founder.key();
        ctx.accounts.registry.treasury = treasury;
        emit!(RegistryCreated {
            registry: ctx.accounts.registry.key(),
            governor: ctx.accounts.founder.key(),
            treasury
        });
        Ok(())
    }
    pub fn nominate(ctx: Context<Govern>, next: Pubkey) -> Result<()> {
        require_keys_eq!(
            ctx.accounts.registry.governor,
            ctx.accounts.signer.key(),
            Fault::Denied
        );
        ctx.accounts.registry.nominee = next;
        emit!(GovernanceProposed {
            registry: ctx.accounts.registry.key(),
            nominee: next
        });
        Ok(())
    }
    pub fn accept_governance(ctx: Context<Govern>) -> Result<()> {
        let r = &mut ctx.accounts.registry;
        require_keys_eq!(r.nominee, ctx.accounts.signer.key(), Fault::Denied);
        r.governor = r.nominee;
        r.nominee = Pubkey::default();
        emit!(GovernanceAccepted {
            registry: r.key(),
            governor: r.governor
        });
        Ok(())
    }
    pub fn set_treasury(ctx: Context<Govern>, next: Pubkey) -> Result<()> {
        let r = &mut ctx.accounts.registry;
        require_keys_eq!(r.governor, ctx.accounts.signer.key(), Fault::Denied);
        require!(next != Pubkey::default(), Fault::Terms);
        emit!(TreasuryChanged {
            registry: r.key(),
            previous: r.treasury,
            current: next,
            actor: ctx.accounts.signer.key(),
        });
        r.treasury = next;
        Ok(())
    }

    pub fn assign_role(ctx: Context<Govern>, role: u8, account: Pubkey) -> Result<()> {
        let r = &mut ctx.accounts.registry;
        require_keys_eq!(r.governor, ctx.accounts.signer.key(), Fault::Denied);
        let slot = match role {
            0 => &mut r.registrar,
            1 => &mut r.risk,
            2 => &mut r.guardian,
            3 => &mut r.finance,
            _ => return err!(Fault::Terms),
        };
        let previous = *slot;
        *slot = account;
        emit!(RoleChanged {
            registry: r.key(), role, previous, current: account,
            actor: ctx.accounts.signer.key(),
        });
        Ok(())
    }

    pub fn assign_roles(
        ctx: Context<Govern>,
        registrar: Pubkey,
        risk: Pubkey,
        guardian: Pubkey,
        finance: Pubkey,
    ) -> Result<()> {
        let r = &mut ctx.accounts.registry;
        require_keys_eq!(r.governor, ctx.accounts.signer.key(), Fault::Denied);
        r.registrar = registrar;
        r.risk = risk;
        r.guardian = guardian;
        r.finance = finance;
        emit!(RolesAssigned {
            registry: r.key(),
            registrar,
            risk,
            guardian,
            finance
        });
        Ok(())
    }
    pub fn register_synthetic(ctx: Context<RegisterSynthetic>, id: Pubkey, symbol: String) -> Result<()> {
        registry::register_symbol(ctx, id, symbol)
    }

    pub fn register_asset(ctx: Context<RegisterAsset>, id: Pubkey) -> Result<()> {
        require!(id != Pubkey::default(), Fault::Terms);
        emit!(AssetRegistered {
            registry: ctx.accounts.registry.key(),
            asset: ctx.accounts.asset.key(),
            id
        });
        Ok(())
    }
    pub fn set_collateral(ctx: Context<SetCollateral>, enabled: bool) -> Result<()> {
        ctx.accounts.asset.collateral = enabled;
        emit!(CollateralChanged {
            registry: ctx.accounts.registry.key(),
            mint: ctx.accounts.mint.key(),
            enabled
        });
        Ok(())
    }
    pub fn register_pair(ctx: Context<RegisterPair>, page_number: u64) -> Result<()> {
        registry::append_fixed_pair(ctx, page_number)
    }
    pub fn activate_v2(ctx: Context<ActivateV2>, require_new_pair: bool) -> Result<()> {
        maintenance_v2::activate_market(ctx, require_new_pair)
    }
    pub fn activate_new(ctx: Context<Activate>) -> Result<()> {
        require_keys_eq!(ctx.accounts.pair.current, Pubkey::default(), Fault::Denied);
        activate(ctx)
    }
    pub fn activate(ctx: Context<Activate>) -> Result<()> {
        let a = ctx.accounts;
        maintenance_v2::legacy_enabled(&a.registry)?;
        if a.maintenance_policy.to_account_info().try_borrow_data()?[..8] == [0;8] {
            a.maintenance_policy.default_bps = 200;
        }
        a.market.terms.maintenance = a.maintenance_policy.default_bps;
        require!(a.market.terms.valid(), Fault::Terms);
        maintenance::enroll(&mut a.maintenance_policy, a.market.key(), &a.governor, &a.system_program)?;
        a.market.managed = true;
        a.membership.registry = a.registry.key();
        a.membership.market = a.market.key();
        emit!(VersionActivated {
            registry: a.registry.key(),
            pair: a.pair.key(),
            previous: a.pair.current,
            current: a.market.key()
        });
        a.pair.current = a.market.key();
        Ok(())
    }
    pub fn open_registered(
        ctx: Context<ManagedOpen>,
        margin: u64,
        lev: u16,
        long: bool,
    ) -> Result<()> {
        ctx.accounts
            .open
            .enter(margin, lev, long, None, ctx.remaining_accounts)
    }
    pub fn open_limit(
        ctx: Context<Open>,
        margin: u64,
        lev: u16,
        long: bool,
        limit: u128,
    ) -> Result<()> {
        require!(!ctx.accounts.funds.market.managed, Fault::Denied);
        ctx.accounts
            .enter(margin, lev, long, Some(limit), ctx.remaining_accounts)
    }
    pub fn open_registered_limit(
        ctx: Context<ManagedOpen>,
        margin: u64,
        lev: u16,
        long: bool,
        limit: u128,
    ) -> Result<()> {
        ctx.accounts
            .open
            .enter(margin, lev, long, Some(limit), ctx.remaining_accounts)
    }
    pub fn read_fee_split(ctx: Context<ReadMarket>) -> Result<FeeSplit> {
        Ok(stake::effective_split(&ctx.accounts.market, ctx.remaining_accounts)?.0)
    }

    pub fn read_item_fee_splits(ctx: Context<ReadMarket>) -> Result<[FeeSplit; 3]> {
        Ok(fees::resolve(&ctx.accounts.market, ctx.remaining_accounts)?.0)
    }
    pub fn set_default_item_fee_split(ctx: Context<ConfigureDefaultSplit>, item: u8, split: Option<FeeSplit>) -> Result<()> {
        let a = ctx.accounts;
        let info = a.config.to_account_info();
        let value = ItemSplits::read(&info.try_borrow_data()?, DEFAULT_BASE)?;
        // New configs start with the historical platform-only default.
        if a.config.split.vault == 0 && a.config.split.stake == 0 && a.config.split.platform == 0 {
            a.config.split.platform = 10000;
        }
        fees::write_item(&info, &a.signer, &a.system_program, DEFAULT_BASE, value, item, split)
    }
    pub fn set_pool_item_fee_split(ctx: Context<ConfigurePoolItem>, item: u8, split: Option<FeeSplit>) -> Result<()> {
        let a = ctx.accounts;
        require!(a.market.managed && (a.registry.governor == a.signer.key() || a.registry.risk == a.signer.key()), Fault::Denied);
        let info = a.market.to_account_info();
        let mut value = ItemSplits::read(&info.try_borrow_data()?, MARKET_BASE)?;
        // Migrate a legacy all-item override without changing the other two items.
        if info.data_len() == MARKET_BASE && a.market.split_override {
            value.mask = 7;
            value.splits = [a.market.fee_split; 3];
        }
        fees::write_item(&info, &a.signer, &a.system_program, MARKET_BASE, value, item, split)
    }
    pub fn set_default_fee_split(ctx: Context<ConfigureDefaultSplit>, split: FeeSplit) -> Result<()> {
        split.validate()?;
        emit!(FeeSplitChanged {
            registry: ctx.accounts.registry.key(),
            market: Pubkey::default(),
            previous: ctx.accounts.config.split,
            current: split,
        });
        fees::reset_items(&ctx.accounts.config.to_account_info(), DEFAULT_BASE)?;
        ctx.accounts.config.split = split;
        Ok(())
    }
    pub fn set_pool_fee_split(ctx: Context<Control>, split: Option<FeeSplit>) -> Result<()> {
        let a = ctx.accounts;
        require!(a.registry.governor == a.signer.key() || a.registry.risk == a.signer.key(), Fault::Denied);
        let previous = if a.market.split_override { a.market.fee_split } else { FeeSplit::default() };
        if let Some(value) = split {
            value.validate()?;
            a.market.fee_split = value;
        }
        if a.market.to_account_info().data_len() > MARKET_BASE {
            let info = a.market.to_account_info();
            let mut items = ItemSplits::read(&info.try_borrow_data()?, MARKET_BASE)?;
            items.mask = if split.is_some() { 7 } else { 0 };
            items.splits = [split.unwrap_or_default(); 3];
            items.revision = items.revision.checked_add(1).ok_or(Fault::Terms)?;
            items.serialize(&mut &mut info.try_borrow_mut_data()?[MARKET_BASE..])?;
        }
        a.market.split_override = split.is_some();
        emit!(FeeSplitChanged {
            registry: a.registry.key(),
            market: a.market.key(),
            previous,
            current: split.unwrap_or_default(),
        });
        Ok(())
    }
    pub fn set_stake_revenue(ctx: Context<EnableStake>, bps: u16) -> Result<()> {
        let a = &mut ctx.accounts.control;
        require!(
            bps <= 10000
                && (a.registry.governor == a.signer.key() || a.registry.risk == a.signer.key()),
            Fault::Denied
        );
        a.market.stake_bps = bps;
        a.market.stake_enabled = true;
        Ok(())
    }
    pub fn migrate_stake_balance(ctx: Context<MigrateStakeBalance>) -> Result<()> {
        stake::migrate_balance(ctx.accounts)
    }
    pub fn init_stake(ctx: Context<InitStake>) -> Result<()> {
        let a = ctx.accounts;
        if a.stake.owner == Pubkey::default() {
            a.stake.owner = a.owner.key();
            a.stake.market = a.market.key();
        }
        require!(a.stake.owner == a.owner.key() && a.stake.market == a.market.key(), Fault::Denied);
        Ok(())
    }
    pub fn redeem_stake(ctx: Context<RedeemStake>, minimum: u64) -> Result<()> {
        stake::redeem(ctx.accounts, minimum)
    }

    pub fn set_builder_fee_cap(ctx: Context<Control>, cap_tenths_bps: u16) -> Result<()> {
        let a = ctx.accounts;
        require!(a.registry.governor == a.signer.key() || a.registry.risk == a.signer.key(), Fault::Denied);
        a.market.configured_builder_cap = cap_tenths_bps;
        a.market.builder_cap_configured = true;
        Ok(())
    }

    pub fn set_trading_fees(
        ctx: Context<Control>,
        open_bps: u16,
        close_bps: u16,
        builder_bps: u16,
    ) -> Result<()> {
        let a = ctx.accounts;
        require!(
            a.registry.governor == a.signer.key() || a.registry.risk == a.signer.key(),
            Fault::Denied
        );
        require!(
            open_bps <= 10000 && close_bps <= 10000 && builder_bps <= 10000,
            Fault::Terms
        );
        a.market.open_bps = open_bps;
        a.market.close_bps = close_bps;
        a.market.builder_bps = builder_bps;
        Ok(())
    }
    pub fn set_market_risk_v2(ctx: Context<MarketRiskV2>, daily:u16,reward:u16,max_leverage:u16,override_bps:Option<u16>) -> Result<()> {
        maintenance_v2::update_market(ctx,daily,reward,max_leverage,override_bps)
    }
    pub fn begin_maintenance_migration(ctx: Context<BeginMaintenanceMigration>, expected: u32) -> Result<()> {
        maintenance_v2::begin(ctx, expected)
    }
    pub fn migrate_maintenance_market(ctx: Context<MigrateMaintenanceMarket>, rollback: bool) -> Result<()> {
        maintenance_v2::migrate_market(ctx, rollback)
    }
    pub fn finish_maintenance_migration(ctx: Context<FinishMaintenanceMigration>, abort: bool) -> Result<()> {
        maintenance_v2::finish(ctx, abort)
    }
    pub fn set_default_maintenance_v2(ctx: Context<UpdateMaintenanceV2>, bps: u16) -> Result<()> {
        maintenance_v2::update_default(ctx, bps)
    }
    pub fn set_default_maintenance<'info>(ctx: Context<'_, '_, 'info, 'info, UpdateMaintenance<'info>>, bps: u16) -> Result<()> {
        maintenance::set_default(ctx, bps)
    }
    pub fn set_market_risk(ctx: Context<MarketMaintenance>, daily: u16, reward: u16, max_leverage: u16, override_bps: Option<u16>) -> Result<()> {
        maintenance::set_market(ctx, daily, reward, max_leverage, override_bps)
    }
    pub fn set_paused(ctx: Context<Control>, stop: bool) -> Result<()> {
        let a = ctx.accounts;
        require!(
            a.registry.governor == a.signer.key()
                || a.registry.guardian == a.signer.key(),
            Fault::Denied
        );
        let (terms, _) = maintenance_v2::terms_for_order(
            &a.market, Some(&a.membership), ctx.remaining_accounts, true,
        )?;
        a.market.paused = stop;
        emit!(MarketConfigured { market: a.market.key(), terms, paused: stop });
        Ok(())
    }
    pub fn set_publisher(ctx: Context<Control>, next: Pubkey) -> Result<()> {
        require!(prices::routing_registry(&ctx.accounts.market.to_account_info().try_borrow_data()?)?.is_none(), Fault::Price);
        let a = ctx.accounts;
        require!(
            (a.registry.governor == a.signer.key() || a.registry.risk == a.signer.key()) && next != Pubkey::default(),
            Fault::Denied
        );
        a.market.publisher = next;
        emit!(PublisherChanged {
            market: a.market.key(),
            publisher: next
        });
        a.market.price = 0;
        a.market.updated = 0;
        Ok(())
    }
    pub fn bind_pump(ctx: Context<BindPump>, pool: bool) -> Result<()> {
        require!(prices::routing_registry(&ctx.accounts.control.market.to_account_info().try_borrow_data()?)?.is_none(), Fault::Price);
        let a = ctx.accounts;
        require!(
            a.control.signer.key() == a.control.registry.governor
                || a.control.signer.key() == a.control.registry.risk,
            Fault::Denied
        );
        require_keys_eq!(a.control.market.quote, WSOL, Fault::Price);
        let sources = if pool {
            let (curve_account, sources) =
                ctx.remaining_accounts.split_last().ok_or(Fault::Price)?;
            require_keys_eq!(
                curve_account.key(),
                pump::curve(&a.mint.key()),
                Fault::Price
            );
            require_keys_eq!(*curve_account.owner, PUMP, Fault::Price);
            let data = curve_account.try_borrow_data()?;
            require!(
                data.starts_with(&[23, 183, 248, 55, 96, 216, 172, 96]) && data.get(48) == Some(&1),
                Fault::Price
            );
            require_keys_eq!(sources.first().ok_or(Fault::Price)?.key(), pump::pool_address(&a.mint.key()), Fault::Price);
            sources
        } else {
            ctx.remaining_accounts
        };
        a.window
            .bind(a.mint.key(), a.mint.decimals, pool, sources)?;
        a.control.market.external_prices = true;
        a.control.market.pump_prices = true;
        Ok(())
    }
    pub fn bind_pumpswap_pool(ctx: Context<BindPump>) -> Result<()> {
        require!(prices::routing_registry(&ctx.accounts.control.market.to_account_info().try_borrow_data()?)?.is_none(), Fault::Price);
        let a = ctx.accounts;
        require!(
            a.control.signer.key() == a.control.registry.governor
                || a.control.signer.key() == a.control.registry.risk,
            Fault::Denied
        );
        require_keys_eq!(a.control.market.quote, WSOL, Fault::Price);
        a.window.bind(a.mint.key(), a.mint.decimals, true, ctx.remaining_accounts)?;
        a.control.market.external_prices = true;
        a.control.market.pump_prices = true;
        Ok(())
    }
    pub fn sample_pump(ctx: Context<SamplePump>) -> Result<()> {
        // Keep the published instruction encoding, but retire all sampling behavior.
        let _ = ctx;
        err!(Fault::Price)
    }
    pub fn set_price_policy(
        ctx: Context<SetPricePolicy>,
        numerator: FeedBinding,
        denominator: FeedBinding,
        max_age: u32,
        max_conf_bps: u16,
    ) -> Result<()> {
        require!(prices::routing_registry(&ctx.accounts.control.market.to_account_info().try_borrow_data()?)?.is_none(), Fault::Price);
        let a = ctx.accounts;
        require!(
            a.control.signer.key() == a.control.registry.governor
                || a.control.signer.key() == a.control.registry.risk,
            Fault::Denied
        );
        let enabled = numerator.account != Pubkey::default();
        if enabled {
            require!(
                max_age > 0 && max_conf_bps <= 10000 && numerator.id != Pubkey::default(),
                Fault::Terms
            );
            require!(
                (denominator.account == Pubkey::default()) == (denominator.id == Pubkey::default()),
                Fault::Terms
            );
        } else {
            require!(
                numerator.id == Pubkey::default()
                    && denominator.account == Pubkey::default()
                    && denominator.id == Pubkey::default(),
                Fault::Terms
            );
        }
        a.policy.set_inner(PricePolicy {
            numerator,
            denominator,
            max_age,
            max_conf_bps,
        });
        a.control.market.external_prices = enabled;
        a.control.market.pump_prices = false;
        a.control.market.price = 0;
        a.control.market.updated = 0;
        emit!(PricePolicyChanged {
            market: a.control.market.key(),
            numerator,
            denominator,
            max_age,
            max_conf_bps
        });
        Ok(())
    }
    pub fn collect_fees(ctx: Context<ManagedFees>, amount: u64) -> Result<()> {
        let a = ctx.accounts;
        require!(amount <= a.funds.market.fees, Fault::Denied);
        a.funds.market.fees -= amount;
        a.funds.pay_to(amount, a.receiver.to_account_info())?;
        emit!(FeesReleased {
            market: a.funds.market.key(),
            executor: a.funds.actor.key(),
            recipient: a.receiver.owner,
            token_account: a.receiver.key(),
            amount,
            fees_after: a.funds.market.fees
        });
        Ok(())
    }
    pub fn mark_price(ctx: Context<ReadMarket>) -> Result<u128> {
        prices::mark(
            &ctx.accounts.market,
            ctx.remaining_accounts,
            Clock::get()?.unix_timestamp,
        )
    }
    pub fn preview(ctx: Context<Preview>) -> Result<Settlement> {
        let now = Clock::get()?.unix_timestamp;
        let mark = prices::mark(&ctx.accounts.market, ctx.remaining_accounts, now)?;
        let a = ctx.accounts;
        let mut r = a.market.result(&a.position, now, mark)?;
        r.payout -= a.market.legacy_close_fee(&a.position, mark, &r)?;
        Ok(r)
    }
    pub fn close<'info>(ctx: Context<'_, '_, '_, 'info, Exit<'info>>, min_payout: u64, deadline: i64) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;
        require!(
            ctx.accounts.position.owner == ctx.accounts.funds.actor.key() && now <= deadline,
            Fault::Denied
        );
        let (remaining, suffix) = hooks::split_suffix(&ctx.accounts.funds.market, ctx.remaining_accounts)?;
        let session = if suffix.is_empty() { None } else { Some(hooks::Session::new(&ctx.accounts.funds, suffix, false)?) };
        let (stake_accounts, rest) =
            stake::split(&ctx.accounts.funds.market, remaining, true)?;
        let feeds = ctx.accounts.release_index(rest)?;
        let mark = prices::mark(&ctx.accounts.funds.market, feeds, now)?;
        let mut r = ctx
            .accounts
            .funds
            .market
            .result(&ctx.accounts.position, now, mark)?;
        let fee = ctx
            .accounts
            .funds
            .market
            .legacy_close_fee(&ctx.accounts.position, mark, &r)?;
        r.payout -= fee;
        ctx.accounts.funds.market.fees = ctx
            .accounts
            .funds
            .market
            .fees
            .checked_add(fee)
            .ok_or(Fault::Terms)?;
        require!(!r.liquidation && r.payout >= min_payout, Fault::Exit);
        ctx.accounts.finish(r, mark, stake_accounts, fee, session.as_ref())
    }
    pub fn liquidate<'info>(ctx: Context<'_, '_, '_, 'info, Exit<'info>>) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;
        let (remaining, suffix) = hooks::split_suffix(&ctx.accounts.funds.market, ctx.remaining_accounts)?;
        let session = if suffix.is_empty() { None } else { Some(hooks::Session::new(&ctx.accounts.funds, suffix, false)?) };
        let (stake_accounts, rest) =
            stake::split(&ctx.accounts.funds.market, remaining, false)?;
        let feeds = ctx.accounts.release_index(rest)?;
        let mark = prices::mark(&ctx.accounts.funds.market, feeds, now)?;
        let r = ctx
            .accounts
            .funds
            .market
            .result(&ctx.accounts.position, now, mark)?;
        require!(r.liquidation, Fault::Exit);
        ctx.accounts.finish(r, mark, stake_accounts, 0, session.as_ref())
    }
    pub fn withdraw_fees(ctx: Context<Funds>, amount: u64) -> Result<()> {
        let f = ctx.accounts;
        require!(
            !f.market.managed && f.actor.key() == f.market.admin && amount <= f.market.fees,
            Fault::Denied
        );
        f.market.fees -= amount;
        f.pay(amount)?;
        emit!(FeesReleased {
            market: f.market.key(),
            executor: f.actor.key(),
            recipient: f.wallet.owner,
            token_account: f.wallet.key(),
            amount,
            fees_after: f.market.fees
        });
        Ok(())
    }
}
#[account(discriminator = [27, 60, 50, 75, 191, 193, 86, 227])]
pub struct Market {
    pub admin: Pubkey,
    pub base: Pubkey,
    pub quote: Pubkey,
    pub publisher: Pubkey,
    pub custody: Pubkey,
    pub bump: u8,
    pub paused: bool,
    pub terms: Risk,
    pub price: u128,
    pub updated: i64,
    pub vault: u64,
    pub collateral: u64,
    pub fees: u64,
    pub managed: bool,
    pub external_prices: bool,
    pub pump_prices: bool,
    pub net_ready: bool,
    pub indexed_margin: u64,
    pub open_bps: u16,
    pub close_bps: u16,
    pub builder_bps: u16,
    pub stake_enabled: bool,
    pub stake_bps: u16,
    // Existing accounts have zero padding here, preserving the 0.1% default.
    pub configured_builder_cap: u16,
    pub builder_cap_configured: bool,
    pub split_override: bool,
    pub fee_split: FeeSplit,
}
fn emit_config(m: &Account<Market>) {
    emit!(MarketConfigured {
        market: m.key(),
        terms: m.terms,
        paused: m.paused
    });
}
impl Market {
    fn legacy_close_fee(&self, p: &Position, mark: u128, r: &Settlement) -> Result<u64> {
        if r.liquidation || self.close_bps == 0 {
            return Ok(0);
        }
        let cost = u128::from(p.margin) * u128::from(p.lev);
        let notional = math::Wide::from(cost) * math::Wide::from(mark) / math::Wide::from(p.entry);
        let fee = notional * math::Wide::from(self.close_bps) / math::Wide::from(10000);
        Ok(fee.min(math::Wide::from(r.payout)).as_u64())
    }

    fn fresh(&self, now: i64) -> Result<()> {
        require!(
            self.price > 0 && (0..=60).contains(&(now - self.updated)),
            Fault::Price
        );
        Ok(())
    }
    fn result(&self, p: &Position, now: i64, mark: u128) -> Result<Settlement> {
        // V0 positions were zero-padded. V1 explicitly pins the same settlement formula.
        require!(matches!(p.rules_version, 0..=2), Fault::Terms);
        Ok(math::evaluate(
            p,
            mark,
            (now - p.opened).max(0) as u64,
            self.vault,
        ))
    }
}
#[account(discriminator = [117, 176, 212, 199, 245, 180, 133, 182])]
pub struct Position {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub margin: u64,
    pub lev: u16,
    pub long: bool,
    pub opened: i64,
    pub entry: u128,
    pub terms: Risk,
    pub rules_version: u8,
    pub indexed: bool,
}
#[derive(Accounts)]
#[instruction(base:Pubkey)]
pub struct Create<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    pub mint: Account<'info, Mint>,
    #[account(init,payer=admin,space=257,seeds=[b"market",admin.key().as_ref(),base.as_ref(),mint.key().as_ref()],bump)]
    pub market: Account<'info, Market>,
    #[account(init,payer=admin,token::mint=mint,token::authority=market,seeds=[b"custody",market.key().as_ref()],bump)]
    pub custody: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}
#[derive(Accounts)]
pub struct Admin<'info> {
    #[account(mut,has_one=admin)]
    pub market: Account<'info, Market>,
    pub admin: Signer<'info>,
}
#[derive(Accounts)]
pub struct Publish<'info> {
    #[account(mut,has_one=publisher)]
    pub market: Account<'info, Market>,
    pub publisher: Signer<'info>,
}
#[derive(Accounts)]
pub struct Funds<'info> {
    #[account(mut)]
    pub actor: Signer<'info>,
    #[account(mut,has_one=custody)]
    pub market: Account<'info, Market>,
    #[account(mut,token::mint=market.quote,token::authority=market)]
    pub custody: Account<'info, TokenAccount>,
    #[account(mut,token::mint=market.quote,token::authority=actor)]
    pub wallet: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
}
impl<'info> Funds<'info> {
    fn pull(&self, amount: u64) -> Result<()> {
        token::transfer(
            CpiContext::new(
                self.token_program.to_account_info(),
                Transfer {
                    from: self.wallet.to_account_info(),
                    to: self.custody.to_account_info(),
                    authority: self.actor.to_account_info(),
                },
            ),
            amount,
        )
    }
    fn pay(&self, amount: u64) -> Result<()> {
        self.pay_to(amount, self.wallet.to_account_info())
    }
    fn pay_to(&self, amount: u64, receiver: AccountInfo<'info>) -> Result<()> {
        let m = &self.market;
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
                self.token_program.to_account_info(),
                Transfer {
                    from: self.custody.to_account_info(),
                    to: receiver,
                    authority: m.to_account_info(),
                },
                &[seeds],
            ),
            amount,
        )
    }
}
#[derive(Accounts)]
pub struct Open<'info> {
    pub funds: Funds<'info>,
    #[account(init,payer=payer,space=130)]
    pub position: Account<'info, Position>,
    #[account(mut)]
    pub payer: Signer<'info>,
    pub system_program: Program<'info, System>,
}
impl Open<'_> {
    fn enter(
        &mut self,
        margin: u64,
        lev: u16,
        long: bool,
        limit: Option<u128>,
        feeds: &[AccountInfo],
    ) -> Result<()> {
        let _ = (margin, lev, long, limit, feeds);
        err!(Fault::Denied)
    }
}
#[derive(Accounts)]
pub struct ReadMarket<'info> {
    pub market: Account<'info, Market>,
}
#[derive(Accounts)]
pub struct Preview<'info> {
    pub market: Account<'info, Market>,
    #[account(has_one=market)]
    pub position: Account<'info, Position>,
}
#[derive(Accounts)]
pub struct Exit<'info> {
    pub funds: Funds<'info>,
    #[account(mut,close=owner,constraint=position.market==funds.market.key(),has_one=owner)]
    pub position: Account<'info, Position>,
    /// CHECK: position's recorded owner receives its rent.
    #[account(mut)]
    pub owner: UncheckedAccount<'info>,
}
impl Exit<'_> {
    fn release_index<'a, 'info>(
        &mut self,
        accounts: &'a [AccountInfo<'info>],
    ) -> Result<&'a [AccountInfo<'info>]> {
        if !self.position.indexed {
            return Ok(accounts);
        }
        let (account, feeds) = accounts.split_last().ok_or(Fault::Denied)?;
        let (key, _) = Pubkey::find_program_address(
            &[
                b"net",
                self.funds.market.key().as_ref(),
                self.position.owner.as_ref(),
            ],
            &crate::ID,
        );
        require!(
            account.is_writable && account.key() == key && account.owner == &crate::ID,
            Fault::Denied
        );
        let mut data = account.try_borrow_mut_data()?;
        let mut net = NetPosition::try_deserialize(&mut &data[..])?;
        net.legacy_margin -= self.position.margin;
        net.try_serialize(&mut &mut data[..])?;
        self.funds.market.indexed_margin -= self.position.margin;
        Ok(feeds)
    }
    fn finish(
        &mut self,
        r: Settlement,
        mark: u128,
        stake_accounts: &[AccountInfo],
        trading: u64,
        session: Option<&hooks::Session>,
    ) -> Result<()> {
        let before_balances = Balances::read(&self.funds);
        let m = &mut self.funds.market;
        let reduced = if session.is_some() {
            netting::narrow(math::Wide::from(self.position.margin) * self.position.lev * math::Wide::from(10u128.pow(30)) / self.position.entry)?
        } else { 0 };
        if let Some(s)=session {s.facts(m,stake_accounts,0,mark,0)?;}
        let trade = hooks::settlement_before(session, m, self.position.owner, reduced)?;
        m.collateral -= self.position.margin;
        m.vault = m.vault - r.paid + r.deposit;
        m.fees += r.fee;
        stake::book(m, stake_accounts, self.position.owner, &r, 0, trading)?;
        hooks::settlement_after(session, m, trade, stake_accounts, &r, trading, mark)?;
        emit!(Settled {
            position: self.position.key(),
            price: mark,
            result: r.clone()
        });
        self.funds.pay(r.reward + r.payout)?;
        let m = &self.funds.market;
        self.funds.wallet.reload()?;
        emit!(PositionChange {
            market: m.key(),
            position: self.position.key(),
            owner: self.position.owner,
            actor: self.funds.actor.key(),
            wallet: self.funds.wallet.key(),
            closing: true,
            long: self.position.long,
            entry: self.position.entry,
            exit_price: mark,
            notional_before: u128::from(self.position.margin) * u128::from(self.position.lev),
            notional_after: 0,
            loss: r.loss,
            magnitude: r.magnitude,
            before_balances,
            after_balances: Balances::read(&self.funds)
        });
        emit!(PositionClosed {
            market: m.key(),
            position: self.position.key(),
            owner: self.position.owner,
            executor: self.funds.actor.key(),
            margin: self.position.margin,
            mark,
            result: r,
            collateral_after: m.collateral,
            vault_after: m.vault,
            fees_after: m.fees
        });
        Ok(())
    }
}
#[event]
pub struct Settled {
    pub position: Pubkey,
    pub price: u128,
    pub result: Settlement,
}
#[error_code]
pub enum Fault {
    Terms,
    Price,
    Denied,
    Exit,
    #[msg("Position closed, reversed, or reopened. Please confirm again.")]
    PositionRound,
    #[msg("Close orders may only reduce an existing position.")]
    ReduceOnly,
}

#[event]
pub struct VersionActivated {
    pub registry: Pubkey,
    pub pair: Pubkey,
    pub previous: Pubkey,
    pub current: Pubkey,
}
