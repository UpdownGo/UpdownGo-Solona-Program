use anchor_lang::prelude::*;
use anchor_lang::solana_program::program::set_return_data;
use atomic_trade_price_interface::Mark;

mod dex_pool;
use dex_pool::__client_accounts_bind_dex_pool;
pub use dex_pool::BindDexPool;
mod doves;
mod phoenix;
use phoenix::__client_accounts_bind_phoenix;
pub use phoenix::{BindPhoenix, PhoenixTerms};
mod pump_cross;
pub use pump_cross::*;
mod scope;
pub use scope::{ScopeBinding, ScopeLeg};
mod sources;
pub use sources::*;

include!(concat!(env!("OUT_DIR"), "/program_id.rs"));

#[program]
pub mod atomic_trade_pricing {
    use super::*;

    pub fn bind_phoenix_equity_v1(
        ctx: Context<BindPhoenix>,
        expected_revision: u64,
        max_age: u32,
        terms: PhoenixTerms,
    ) -> Result<()> {
        phoenix::bind(phoenix::KIND, ctx, expected_revision, max_age, terms)
    }

    pub fn bind_phoenix_mark_v1(
        ctx: Context<BindPhoenix>,
        expected_revision: u64,
        max_age: u32,
        terms: PhoenixTerms,
    ) -> Result<()> {
        phoenix::bind(phoenix::MARK_KIND, ctx, expected_revision, max_age, terms)
    }

    pub fn migrate_phoenix_mark_v1(
        ctx: Context<SetSupplyGuard>,
        expected_revision: u64,
    ) -> Result<()> {
        phoenix::migrate(ctx, expected_revision)
    }

    pub fn bootstrap_phoenix_equity_v1(ctx: Context<BootstrapPumpCross>) -> Result<()> {
        let a = ctx.accounts;
        require!(phoenix::is_equity(a.source.kind), PricingError::Layout);
        let (price, _) = PhoenixTerms::load(&a.source.to_account_info())?.read(
            &a.source,
            ctx.remaining_accounts,
            &Clock::get()?,
        )?;
        pump_cross::publish_bootstrap(a, price)
    }

    pub fn set_chainlink_provider_v1(
        ctx: Context<SetChainlinkProvider>,
        expected_revision: u64,
    ) -> Result<()> {
        let a = ctx.accounts;
        let registry =
            atomic_trade::Registry::try_deserialize(&mut &a.registry.try_borrow_data()?[..])?;
        require_keys_eq!(registry.governor, a.governor.key(), PricingError::Authority);
        require!(
            expected_revision == a.provider.revision,
            PricingError::Revision
        );
        a.provider.store = a.store.key();
        a.provider.revision = expected_revision
            .checked_add(1)
            .ok_or(PricingError::Revision)?;
        emit!(ChainlinkProviderChanged {
            registry: a.registry.key(),
            store: a.store.key(),
            revision: a.provider.revision
        });
        Ok(())
    }

    pub fn bind_chainlink_feeds_v1(
        ctx: Context<BindChainlinkFeeds>,
        expected_revision: u64,
        max_age: u32,
    ) -> Result<()> {
        let a = ctx.accounts;
        a.governance.authorize()?;
        require_keys_eq!(
            a.governance.operator.key(),
            Pubkey::new_from_array(
                a.governance.registry.try_borrow_data()?[8..40]
                    .try_into()
                    .unwrap()
            ),
            PricingError::Authority
        );
        require!(
            revision(&a.policy)? == expected_revision,
            PricingError::Revision
        );
        require!(
            (1..=86400).contains(&max_age) && ctx.remaining_accounts.len() == 2,
            PricingError::Layout
        );
        require!(!phoenix::is_equity(a.source.kind), PricingError::Layout);
        let feeds = ctx.remaining_accounts;
        require_keys_neq!(feeds[0].key(), feeds[1].key(), PricingError::Mark);
        let market = a.governance.market.key();
        a.source.market = market;
        a.source.base = Pubkey::new_from_array(
            a.governance.market.try_borrow_data()?[40..72]
                .try_into()
                .unwrap(),
        );
        if matches!(
            a.source.kind,
            doves::KIND
                | pump_cross::DOVES
                | pump_cross::SCOPE
                | dex_pool::DLMM
                | dex_pool::DLMM_DOVES
                | dex_pool::AMM_V4_DOVES
        ) {
            a.source.to_account_info().resize(ScopeBinding::OFFSET)?;
        }
        a.source.kind = 7;
        a.source.max_age = max_age;
        a.source.accounts = [feeds[0].key(), feeds[1].key(), a.provider.store];
        a.source.read(feeds, Clock::get()?.unix_timestamp)?;
        a.policy.market = market;
        a.policy.main_program = MAIN_PROGRAM;
        a.policy.publisher = Pubkey::default();
        a.policy.price18 = 0;
        a.policy.observed_at = 0;
        let revision = expected_revision
            .checked_add(1)
            .ok_or(PricingError::Revision)?;
        emit!(ChainlinkFeedsBound {
            market,
            numerator: feeds[0].key(),
            denominator: feeds[1].key(),
            store: a.provider.store,
            max_age,
            revision
        });
        write_revision(&a.policy, revision)
    }

    pub fn set_scope_provider_v1(
        ctx: Context<SetScopeProvider>,
        expected_revision: u64,
    ) -> Result<()> {
        let a = ctx.accounts;
        let registry =
            atomic_trade::Registry::try_deserialize(&mut &a.registry.try_borrow_data()?[..])?;
        require_keys_eq!(registry.governor, a.governor.key(), PricingError::Authority);
        require!(
            expected_revision == a.provider.revision,
            PricingError::Revision
        );
        a.provider.store = a.store.key();
        a.provider.revision = expected_revision
            .checked_add(1)
            .ok_or(PricingError::Revision)?;
        emit!(ScopeProviderChanged {
            registry: a.registry.key(),
            store: a.store.key(),
            revision: a.provider.revision
        });
        Ok(())
    }

    pub fn bind_scope_feeds_v1(
        ctx: Context<BindScopeFeeds>,
        expected_revision: u64,
        max_age: u32,
        legs: [ScopeLeg; 2],
    ) -> Result<()> {
        let a = ctx.accounts;
        a.governance.authorize()?;
        require_keys_eq!(
            a.governance.operator.key(),
            Pubkey::new_from_array(
                a.governance.registry.try_borrow_data()?[8..40]
                    .try_into()
                    .unwrap()
            ),
            PricingError::Authority
        );
        require!(
            revision(&a.policy)? == expected_revision,
            PricingError::Revision
        );
        require!(
            (1..=86400).contains(&max_age) && ctx.remaining_accounts.len() == 4,
            PricingError::Layout
        );
        require!(!phoenix::is_equity(a.source.kind), PricingError::Layout);
        let feeds = ctx.remaining_accounts;
        require!(legs[0].stream != legs[1].stream, PricingError::Mark);
        let market = a.governance.market.key();
        a.source.market = market;
        a.source.base = Pubkey::new_from_array(
            a.governance.market.try_borrow_data()?[40..72]
                .try_into()
                .unwrap(),
        );
        a.source.kind = 8;
        a.source.max_age = max_age;
        a.source.accounts = [feeds[0].key(), feeds[1].key(), a.provider.store];
        let binding = ScopeBinding {
            mappings: [feeds[2].key(), feeds[3].key()],
            legs,
        };
        binding.read(&a.source, feeds, Clock::get()?.unix_timestamp)?;
        let info = a.source.to_account_info();
        let space = ScopeBinding::OFFSET + ScopeBinding::INIT_SPACE;
        if info.data_len() != space {
            let rent = Rent::get()?
                .minimum_balance(space)
                .saturating_sub(info.lamports());
            if rent > 0 {
                anchor_lang::system_program::transfer(
                    CpiContext::new(
                        a.system_program.to_account_info(),
                        anchor_lang::system_program::Transfer {
                            from: a.payer.to_account_info(),
                            to: info.clone(),
                        },
                    ),
                    rent,
                )?;
            }
            info.resize(space)?;
        }
        binding.serialize(&mut &mut info.try_borrow_mut_data()?[ScopeBinding::OFFSET..])?;
        a.policy.market = market;
        a.policy.main_program = MAIN_PROGRAM;
        a.policy.publisher = Pubkey::default();
        a.policy.price18 = 0;
        a.policy.observed_at = 0;
        let revision = expected_revision
            .checked_add(1)
            .ok_or(PricingError::Revision)?;
        emit!(ScopeFeedsBound {
            legs,
            mappings: binding.mappings,
            market,
            numerator: feeds[0].key(),
            denominator: feeds[1].key(),
            store: a.provider.store,
            max_age,
            revision
        });
        write_revision(&a.policy, revision)
    }

    pub fn bind_dex_pool_v1(
        ctx: Context<BindDexPool>,
        expected_revision: u64,
        kind: u8,
        max_age: u32,
        min_base: u64,
        min_quote: u64,
    ) -> Result<()> {
        dex_pool::bind(
            ctx,
            expected_revision,
            kind,
            max_age,
            dex_pool::Depth {
                base: min_base,
                quote: min_quote,
            },
            false,
        )
    }
    pub fn bind_dex_pool_v2(
        ctx: Context<BindDexPool>,
        expected_revision: u64,
        kind: u8,
        max_age: u32,
        min_base: u64,
        min_quote: u64,
    ) -> Result<()> {
        dex_pool::bind(
            ctx,
            expected_revision,
            kind,
            max_age,
            dex_pool::Depth {
                base: min_base,
                quote: min_quote,
            },
            true,
        )
    }
    pub fn bootstrap_dex_pool_v1(ctx: Context<BootstrapPumpCross>) -> Result<()> {
        let a = &ctx.accounts;
        let (price, _) = dex_pool::read(
            &a.source,
            &a.source.to_account_info(),
            ctx.remaining_accounts,
            Clock::get()?.unix_timestamp,
        )?;
        pump_cross::publish_bootstrap(a, price)
    }

    pub fn bootstrap_pump_cross_v1(ctx: Context<BootstrapPumpCross>) -> Result<()> {
        pump_cross::bootstrap(ctx)
    }

    pub fn bind_pump_cross_v1(
        ctx: Context<BindPumpCross>,
        expected_revision: u64,
        max_age: u32,
        min_wsol_reserve: u64,
        scope_legs: Option<[ScopeLeg; 2]>,
    ) -> Result<()> {
        pump_cross::bind(
            ctx,
            expected_revision,
            max_age,
            min_wsol_reserve,
            scope_legs,
        )
    }

    pub fn bind_doves_v1(
        ctx: Context<BindDoves>,
        expected_revision: u64,
        max_age: u32,
        base_oracle_mint: Pubkey,
    ) -> Result<()> {
        let a = &mut ctx.accounts.control;
        let next = a.next_governor_revision(expected_revision)?;
        require!(
            matches!(a.source.kind, 8 | doves::KIND) && (1..=86400).contains(&max_age),
            PricingError::Layout
        );
        let market = a.governance.market.try_borrow_data()?;
        require!(
            market[40..72] == a.source.base.to_bytes(),
            PricingError::Layout
        );
        let quote = Pubkey::new_from_array(market[72..104].try_into().unwrap());
        require!(
            base_oracle_mint != Pubkey::default() && base_oracle_mint != quote,
            PricingError::Mark
        );
        let [base_feed, quote_feed] = ctx.remaining_accounts else {
            return err!(PricingError::Layout);
        };
        let binding = doves::Binding {
            feeds: [base_feed.key(), quote_feed.key()],
            mints: [base_oracle_mint, quote],
            max_age,
        };
        binding.read(ctx.remaining_accounts, Clock::get()?.unix_timestamp)?;
        let info = a.source.to_account_info();
        let size = doves::Binding::OFFSET + doves::Binding::INIT_SPACE;
        if a.source.kind == 8 {
            ScopeBinding::load(&info)?;
            let rent = Rent::get()?
                .minimum_balance(size)
                .saturating_sub(info.lamports());
            if rent > 0 {
                anchor_lang::system_program::transfer(
                    CpiContext::new(
                        ctx.accounts.system_program.to_account_info(),
                        anchor_lang::system_program::Transfer {
                            from: ctx.accounts.payer.to_account_info(),
                            to: info.clone(),
                        },
                    ),
                    rent,
                )?;
            }
            info.resize(size)?;
        } else {
            doves::Binding::load(&info)?;
        }
        binding.serialize(&mut &mut info.try_borrow_mut_data()?[doves::Binding::OFFSET..])?;
        a.source.kind = doves::KIND;
        emit!(doves::DovesSelectionChanged {
            market: a.source.market,
            mechanism: doves::KIND,
            feeds: binding.feeds,
            max_age,
            revision: next
        });
        write_revision(&a.policy, next)
    }

    pub fn restore_scope_v1(ctx: Context<SetSupplyGuard>, expected_revision: u64) -> Result<()> {
        let a = ctx.accounts;
        let next = a.next_governor_revision(expected_revision)?;
        require!(a.source.kind == doves::KIND, PricingError::Layout);
        let info = a.source.to_account_info();
        doves::Binding::load(&info)?;
        info.resize(doves::Binding::OFFSET)?;
        ScopeBinding::load(&info)?.read(
            &a.source,
            ctx.remaining_accounts,
            Clock::get()?.unix_timestamp,
        )?;
        a.source.kind = 8;
        emit!(doves::DovesSelectionChanged {
            market: a.source.market,
            mechanism: 8,
            feeds: [a.source.accounts[0], a.source.accounts[1]],
            max_age: a.source.max_age,
            revision: next
        });
        write_revision(&a.policy, next)
    }

    pub fn set_spot_floor_v1(
        ctx: Context<SetSpotFloor>,
        expected_revision: u64,
        minimum: u64,
    ) -> Result<()> {
        configure_floor(ctx, expected_revision, minimum, false)
    }

    pub fn set_two_sided_floor_v1(
        ctx: Context<SetSpotFloor>,
        expected_revision: u64,
        minimum: u64,
    ) -> Result<()> {
        configure_floor(ctx, expected_revision, minimum, true)
    }

    pub fn set_supply_guard_v1(
        ctx: Context<SetSupplyGuard>,
        expected_revision: u64,
        enabled: bool,
    ) -> Result<()> {
        let a = ctx.accounts;
        a.governance.authorize()?;
        require!(
            matches!(a.source.kind, 2 | 6) && revision(&a.policy)? == expected_revision,
            PricingError::Revision
        );
        a.source.kind = if enabled { 6 } else { 2 };
        a.source
            .read(ctx.remaining_accounts, Clock::get()?.unix_timestamp)?;
        write_revision(
            &a.policy,
            expected_revision
                .checked_add(1)
                .ok_or(PricingError::Revision)?,
        )
    }

    pub fn import_source_v1(ctx: Context<ImportSource>) -> Result<()> {
        let a = ctx.accounts;
        a.governance.authorize()?;
        a.source.import(&a.governance.market, &a.legacy)?;
        a.source
            .read(ctx.remaining_accounts, Clock::get()?.unix_timestamp)?;
        a.policy.market = a.governance.market.key();
        a.policy.main_program = MAIN_PROGRAM;
        write_revision(&a.policy, 1)
    }

    pub fn create_policy_v1(ctx: Context<CreatePolicy>, publisher: Pubkey) -> Result<()> {
        let a = ctx.accounts;
        a.governance.authorize()?;
        let policy = &mut a.policy;
        policy.market = a.governance.market.key();
        policy.main_program = MAIN_PROGRAM;
        let revision = update_publisher(policy, 0, 0, publisher)?;
        write_revision(policy, revision)?;
        Ok(())
    }

    pub fn set_policy_v1(
        ctx: Context<SetPolicy>,
        expected_revision: u64,
        publisher: Pubkey,
    ) -> Result<()> {
        let a = ctx.accounts;
        a.governance.authorize()?;
        require!(
            a.policy.observed_at != phoenix::AUTOMATIC_ONLY,
            PricingError::Publisher
        );
        let current = revision(&a.policy)?;
        let next = update_publisher(&mut a.policy, current, expected_revision, publisher)?;
        write_revision(&a.policy, next)
    }

    pub fn get_policy_v1(ctx: Context<ReadMark>) -> Result<PolicyView> {
        let p = &ctx.accounts.policy;
        let (mechanism, max_age) = if p.publisher == Pubkey::default() {
            let source = sources::Source::load(
                ctx.remaining_accounts.first().ok_or(PricingError::Layout)?,
                p.market,
            )?;
            (
                source.kind,
                if source.kind == doves::KIND {
                    doves::Binding::load(&ctx.remaining_accounts[0])?.max_age
                } else {
                    source.max_age
                },
            )
        } else {
            (0, 60)
        };
        Ok(PolicyView {
            market: p.market,
            revision: revision(p)?,
            publisher: p.publisher,
            mechanism,
            max_age,
        })
    }

    pub fn configure_publisher(ctx: Context<ConfigurePublisher>, publisher: Pubkey) -> Result<()> {
        require!(
            ctx.accounts.policy.to_account_info().data_len() == LEGACY_SIZE,
            PricingError::Layout
        );
        require_keys_neq!(publisher, Pubkey::default(), PricingError::Publisher);
        let policy = &mut ctx.accounts.policy;
        policy.market = ctx.accounts.market.key();
        policy.main_program = *ctx.accounts.market.owner;
        if publisher != policy.publisher {
            policy.price18 = 0;
            policy.observed_at = 0;
        }
        policy.publisher = publisher;
        Ok(())
    }

    pub fn publish(ctx: Context<Publish>, price18: u128, observed_at: i64) -> Result<()> {
        let policy = &mut ctx.accounts.policy;
        let now = Clock::get()?.unix_timestamp;
        require!(valid_mark(price18, observed_at, now), PricingError::Mark);
        require!(observed_at >= policy.observed_at, PricingError::Mark);
        policy.price18 = price18;
        policy.observed_at = observed_at;
        Ok(())
    }

    pub fn list_mark_price_accounts_v1(ctx: Context<ReadMark>) -> Result<()> {
        let policy = &ctx.accounts.policy;
        let mut addresses = Vec::new();
        if policy.publisher == Pubkey::default() {
            let info = ctx.remaining_accounts.first().ok_or(PricingError::Layout)?;
            let source = sources::Source::load(info, policy.market)?;
            addresses.push(info.key().to_bytes());
            let count = match source.kind {
                5 => {
                    let feeds = crate::scope::feed_accounts(&source.scope_policy())?;
                    addresses.extend(feeds.iter().map(|key| key.to_bytes()));
                    0
                }
                8 => {
                    let binding = ScopeBinding::load(info)?;
                    addresses.extend(
                        source.accounts[..2]
                            .iter()
                            .chain(binding.mappings.iter())
                            .map(|k| k.to_bytes()),
                    );
                    0
                }
                dex_pool::DLMM | dex_pool::DLMM_DOVES if ctx.remaining_accounts.len() == 2 => {
                    let pool = &ctx.remaining_accounts[1];
                    let binding = dex_pool::QuoteBinding::load(info)?;
                    let (_, _, array) = dex_pool::active_array(&source, &binding, pool)?;
                    let mut keys = dex_pool::keys(&source, &binding)?;
                    keys[1] = array;
                    addresses.extend(keys.iter().map(|key| key.to_bytes()));
                    0
                }
                dex_pool::DLMM | dex_pool::DLMM_DOVES | dex_pool::AMM_V4_DOVES => {
                    addresses.extend(
                        dex_pool::keys(&source, &dex_pool::QuoteBinding::load(info)?)?
                            .iter()
                            .map(|key| key.to_bytes()),
                    );
                    0
                }
                pump_cross::DOVES | pump_cross::SCOPE => {
                    addresses.extend(
                        PoolBinding::load(info)?
                            .keys(&source)
                            .iter()
                            .map(|k| k.to_bytes()),
                    );
                    0
                }
                doves::KIND => {
                    addresses.extend(doves::Binding::load(info)?.feeds.map(|key| key.to_bytes()));
                    0
                }
                1 | 7 | phoenix::MARK_KIND => 2,
                6 => {
                    addresses.push(source.base.to_bytes());
                    3
                }
                2 | phoenix::KIND => 3,
                3 | 4 => {
                    let floor = Pubkey::find_program_address(
                        &[b"liquidity-floor", policy.market.as_ref()],
                        &crate::ID,
                    )
                    .0;
                    addresses.push(floor.to_bytes());
                    3
                }
                _ => return err!(PricingError::Layout),
            };
            addresses.extend(source.accounts[..count].iter().map(|key| key.to_bytes()));
        }
        let result = atomic_trade_price_interface::MarkPriceAccounts {
            market: policy.market.to_bytes(),
            revision: revision(policy)?,
            addresses,
        };
        set_return_data(&result.encode().ok_or(PricingError::Layout)?);
        Ok(())
    }

    // Observer simulations only. The following main-program mark_price call
    // validates the live price and remains the sole price return value.
    pub fn read_phoenix_snapshot_v1(ctx: Context<ReadMark>) -> Result<()> {
        phoenix::snapshot(phoenix::MARK_KIND, ctx.accounts, ctx.remaining_accounts)
    }

    pub fn read_phoenix_equity_snapshot_v1(ctx: Context<ReadMark>) -> Result<()> {
        phoenix::snapshot(phoenix::KIND, ctx.accounts, ctx.remaining_accounts)
    }

    pub fn read_mark_v1(ctx: Context<ReadMark>) -> Result<()> {
        let policy = &ctx.accounts.policy;
        let now = Clock::get()?.unix_timestamp;
        let (price18, observed_at) = if policy.publisher == Pubkey::default() {
            let (info, feeds) = ctx
                .remaining_accounts
                .split_first()
                .ok_or(PricingError::Layout)?;
            let source = sources::Source::load(info, policy.market)?;
            if matches!(
                source.kind,
                dex_pool::DLMM | dex_pool::DLMM_DOVES | dex_pool::AMM_V4_DOVES
            ) {
                dex_pool::read(&source, info, feeds, now)?
            } else if matches!(source.kind, pump_cross::DOVES | pump_cross::SCOPE) {
                PoolBinding::load(info)?.read(&source, feeds, now)?
            } else if phoenix::is_equity(source.kind) {
                PhoenixTerms::load(info)?.read(&source, feeds, &Clock::get()?)?
            } else if source.kind == doves::KIND {
                doves::Binding::load(info)?.read(feeds, now)?
            } else if source.kind == 8 {
                ScopeBinding::load(info)?.read(&source, feeds, now)?
            } else {
                source.read(feeds, now)?
            }
        } else {
            require!(
                valid_mark(policy.price18, policy.observed_at, now),
                PricingError::Mark
            );
            (policy.price18, policy.observed_at)
        };
        set_return_data(
            &Mark {
                market: policy.market.to_bytes(),
                price18,
                observed_at,
            }
            .encode(),
        );
        Ok(())
    }
}

fn valid_mark(price18: u128, observed_at: i64, now: i64) -> bool {
    (1..(1u128 << 96)).contains(&price18)
        && observed_at > 0
        && now
            .checked_sub(observed_at)
            .is_some_and(|age| (0..=60).contains(&age))
}

#[account]
#[derive(InitSpace)]
pub struct Policy {
    pub main_program: Pubkey,
    pub market: Pubkey,
    pub publisher: Pubkey,
    pub price18: u128,
    pub observed_at: i64,
}

#[derive(Accounts)]
pub struct ConfigurePublisher<'info> {
    /// CHECK: The owning program authorizes policy changes through its market-specific PDA.
    pub market: UncheckedAccount<'info>,
    #[account(seeds = [b"pricing-authority", market.key().as_ref()], bump, seeds::program = market.owner)]
    pub authority: Signer<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(init_if_needed, payer = payer, space = 8 + Policy::INIT_SPACE,
        seeds = [b"policy", market.owner.as_ref(), market.key().as_ref()], bump)]
    pub policy: Account<'info, Policy>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct Publish<'info> {
    pub publisher: Signer<'info>,
    #[account(mut, has_one = publisher)]
    pub policy: Account<'info, Policy>,
}

#[derive(Accounts)]
pub struct ReadMark<'info> {
    /// CHECK: Bound to the canonical policy by its owner and public key.
    pub market: UncheckedAccount<'info>,
    #[account(has_one = market, seeds = [b"policy", market.owner.as_ref(), market.key().as_ref()], bump)]
    pub policy: Account<'info, Policy>,
}

#[error_code]
pub enum PricingError {
    #[msg("Invalid publisher")]
    Publisher,
    #[msg("Invalid or stale market price")]
    Mark,
    #[msg("Unknown pricing account layout")]
    Layout,
    #[msg("Unauthorized market or pricing operator")]
    Authority,
    #[msg("Stale policy revision")]
    Revision,
}

#[cfg(test)]
mod policy_tests {
    use super::*;

    #[test]
    fn updating_a_policy_checks_revision_and_invalidates_the_previous_publisher_quote() {
        let original = Pubkey::new_unique();
        let mut policy = Policy {
            main_program: Pubkey::new_unique(),
            market: Pubkey::new_unique(),
            publisher: original,
            price18: 123,
            observed_at: 42,
        };
        let next = Pubkey::new_unique();
        assert!(update_publisher(&mut policy, 7, 6, next).is_err());
        assert_eq!((policy.publisher, policy.price18), (original, 123));
        assert_eq!(update_publisher(&mut policy, 7, 7, next).unwrap(), 8);
        assert_eq!(
            (policy.publisher, policy.price18, policy.observed_at),
            (next, 0, 0)
        );
    }
}

fn update_publisher(
    policy: &mut Policy,
    current: u64,
    expected: u64,
    publisher: Pubkey,
) -> Result<u64> {
    require!(current == expected, PricingError::Revision);
    require_keys_neq!(publisher, Pubkey::default(), PricingError::Publisher);
    let next = current.checked_add(1).ok_or(PricingError::Revision)?;
    if policy.publisher != publisher {
        policy.publisher = publisher;
        policy.price18 = 0;
        policy.observed_at = 0;
    }
    Ok(next)
}

const LEGACY_SIZE: usize = 8 + Policy::INIT_SPACE;
const POLICY_SIZE: usize = LEGACY_SIZE + 8;

fn revision(policy: &Account<Policy>) -> Result<u64> {
    let info = policy.to_account_info();
    let data = info.try_borrow_data()?;
    if data.len() == LEGACY_SIZE {
        return Ok(0);
    }
    require!(data.len() == POLICY_SIZE, PricingError::Layout);
    Ok(u64::from_le_bytes(
        data[LEGACY_SIZE..]
            .try_into()
            .map_err(|_| PricingError::Layout)?,
    ))
}

fn write_revision(policy: &Account<Policy>, revision: u64) -> Result<()> {
    let info = policy.to_account_info();
    require!(info.data_len() == POLICY_SIZE, PricingError::Layout);
    info.try_borrow_mut_data()?[LEGACY_SIZE..].copy_from_slice(&revision.to_le_bytes());
    emit!(PolicyChangedV1 {
        market: policy.market,
        revision,
        publisher: policy.publisher
    });
    Ok(())
}

#[event]
pub struct PolicyChangedV1 {
    pub market: Pubkey,
    pub revision: u64,
    pub publisher: Pubkey,
}

#[derive(AnchorSerialize, AnchorDeserialize)]
pub struct PolicyView {
    pub market: Pubkey,
    pub revision: u64,
    pub publisher: Pubkey,
    pub mechanism: u8,
    pub max_age: u32,
}

#[derive(Accounts)]
pub struct PolicyGovernance<'info> {
    pub operator: Signer<'info>,
    /// CHECK: Owner constrained here; layout and current roles checked by authorize.
    #[account(owner = MAIN_PROGRAM)]
    pub registry: UncheckedAccount<'info>,
    /// CHECK: Market layout checked below and bound by the canonical membership.
    #[account(owner = MAIN_PROGRAM)]
    pub market: UncheckedAccount<'info>,
    /// CHECK: Registry and market fields checked below.
    #[account(owner = MAIN_PROGRAM, seeds = [b"membership", market.key().as_ref()], bump, seeds::program = MAIN_PROGRAM)]
    pub membership: UncheckedAccount<'info>,
    /// CHECK: Must select this price program for the supplied registry.
    #[account(owner = MAIN_PROGRAM, seeds = [b"registry-pricing", registry.key().as_ref()], bump, seeds::program = MAIN_PROGRAM)]
    pub routing: UncheckedAccount<'info>,
}

impl PolicyGovernance<'_> {
    fn authorize(&self) -> Result<()> {
        self.authorize_market(false)
    }

    fn authorize_market(&self, allow_hooks: bool) -> Result<()> {
        let registry = self.registry.try_borrow_data()?;
        let member = self.membership.try_borrow_data()?;
        let market = self.market.try_borrow_data()?;
        let routing = self.routing.try_borrow_data()?;
        require!(
            matches!(registry.len(), 232 | 233)
                && registry.starts_with(&[47, 174, 110, 246, 184, 182, 252, 218]),
            PricingError::Layout
        );
        require!(
            matches!(member.len(), 72 | 75)
                && member.starts_with(&[231, 141, 180, 98, 109, 168, 175, 166]),
            PricingError::Layout
        );
        require!(
            (matches!(market.len(), 257 | 285 | 318) || (allow_hooks && market.len() == 383))
                && market.starts_with(&[27, 60, 50, 75, 191, 193, 86, 227]),
            PricingError::Layout
        );
        require!(
            routing.len() == 72 && routing.starts_with(&[147, 244, 183, 111, 65, 215, 116, 199]),
            PricingError::Layout
        );
        require!(
            &member[8..40] == self.registry.key.as_ref()
                && &member[40..72] == self.market.key.as_ref()
                && &routing[8..40] == self.registry.key.as_ref()
                && &routing[40..72] == crate::ID.as_ref(),
            PricingError::Authority
        );
        let signer = self.operator.key();
        require!(
            &registry[8..40] == signer.as_ref() || &registry[104..136] == signer.as_ref(),
            PricingError::Authority
        );
        Ok(())
    }
}

#[derive(Accounts)]
pub struct CreatePolicy<'info> {
    pub governance: PolicyGovernance<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(init, payer = payer, space = POLICY_SIZE,
        seeds = [b"policy", MAIN_PROGRAM.as_ref(), governance.market.key().as_ref()], bump)]
    pub policy: Account<'info, Policy>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct SetPolicy<'info> {
    pub governance: PolicyGovernance<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(mut, seeds = [b"policy", MAIN_PROGRAM.as_ref(), governance.market.key().as_ref()], bump,
        constraint = policy.market == governance.market.key() && policy.main_program == MAIN_PROGRAM @ PricingError::Authority,
        constraint = matches!(policy.to_account_info().data_len(), LEGACY_SIZE | POLICY_SIZE) @ PricingError::Layout,
        realloc = POLICY_SIZE, realloc::payer = payer, realloc::zero = true)]
    pub policy: Account<'info, Policy>,
    pub system_program: Program<'info, System>,
}

fn configure_floor(
    ctx: Context<SetSpotFloor>,
    expected_revision: u64,
    minimum: u64,
    two_sided: bool,
) -> Result<()> {
    let a = ctx.accounts;
    a.governance.authorize()?;
    require!(
        matches!(a.source.kind, 2 | 3 | 4) && revision(&a.policy)? == expected_revision,
        PricingError::Revision
    );
    a.source.kind = 2;
    a.source
        .read(ctx.remaining_accounts, Clock::get()?.unix_timestamp)?;
    if minimum > 0 {
        require!(
            sources::raw_reserve(&ctx.remaining_accounts[2])? >= minimum,
            PricingError::Mark
        );
        if two_sided {
            sources::base_reserve_floor(
                sources::raw_reserve(&ctx.remaining_accounts[1])?,
                a.source.decimals,
            )?;
        }
        a.source.kind = if two_sided { 4 } else { 3 };
    }
    a.floor.market = a.policy.market;
    a.floor.min_raw_quote = minimum;
    write_revision(
        &a.policy,
        expected_revision
            .checked_add(1)
            .ok_or(PricingError::Revision)?,
    )
}

#[derive(Accounts)]
pub struct BindDoves<'info> {
    pub control: SetSupplyGuard<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    pub system_program: Program<'info, System>,
}

impl SetSupplyGuard<'_> {
    fn next_governor_revision(&self, expected: u64) -> Result<u64> {
        self.governance.authorize()?;
        let registry = atomic_trade::Registry::try_deserialize(
            &mut &self.governance.registry.try_borrow_data()?[..],
        )?;
        require_keys_eq!(
            registry.governor,
            self.governance.operator.key(),
            PricingError::Authority
        );
        require!(revision(&self.policy)? == expected, PricingError::Revision);
        expected
            .checked_add(1)
            .ok_or_else(|| error!(PricingError::Revision))
    }
}
