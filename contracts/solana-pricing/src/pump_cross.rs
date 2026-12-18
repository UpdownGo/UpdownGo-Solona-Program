use super::*;
use crate::scope::Wide;
use crate::sources::Source;
use atomic_trade::{PumpWindow, WSOL};

pub const DOVES: u8 = 10;
pub const SCOPE: u8 = 11;

#[derive(AnchorSerialize, AnchorDeserialize, InitSpace)]
pub struct PoolBinding {
    pub scope: ScopeBinding,
    pub pool: Pubkey,
    pub base_vault: Pubkey,
    pub wsol_vault: Pubkey,
    pub quote: Pubkey,
    pub min_wsol_reserve: u64,
}

impl PoolBinding {
    pub const SPACE: usize = ScopeBinding::OFFSET + Self::INIT_SPACE;
    pub fn load(info: &AccountInfo) -> Result<Self> {
        let data = info.try_borrow_data()?;
        require!(data.len() == Self::SPACE, PricingError::Layout);
        Ok(Self::try_from_slice(&data[ScopeBinding::OFFSET..])?)
    }

    pub fn keys(&self, source: &Source) -> Vec<Pubkey> {
        let mut keys = vec![
            self.pool,
            self.base_vault,
            self.wsol_vault,
            source.accounts[0],
            source.accounts[1],
        ];
        if source.kind == SCOPE {
            keys.extend(self.scope.mappings);
        }
        keys
    }

    pub fn read(&self, source: &Source, feeds: &[AccountInfo], now: i64) -> Result<(u128, i64)> {
        require!(feeds.len() >= 3, PricingError::Layout);
        let (pool, rate_feeds) = feeds.split_at(3);
        let window = PumpWindow {
            source: self.pool,
            base_vault: self.base_vault,
            quote_vault: self.wsol_vault,
            decimals: source.decimals,
            pool: true,
            ..Default::default()
        };
        let spot = window.spot(source.base, pool)?;
        require!(
            raw_reserve(&pool[2])? >= self.min_wsol_reserve,
            PricingError::Mark
        );
        let (rate, observed) = match source.kind {
            DOVES => doves::Binding {
                feeds: [source.accounts[0], source.accounts[1]],
                mints: [WSOL, self.quote],
                max_age: source.max_age,
            }
            .read(rate_feeds, now)?,
            SCOPE => self.scope.read(source, rate_feeds, now)?,
            _ => return err!(PricingError::Layout),
        };
        let mark = Wide::from(spot) * Wide::from(rate) / Wide::from(1_000_000_000_000_000_000u64);
        require!(
            !mark.is_zero() && mark < Wide::from(1u128 << 96),
            PricingError::Mark
        );
        Ok((mark.as_u128(), observed))
    }
}

#[derive(Accounts)]
pub struct BindPumpCross<'info> {
    pub governance: PolicyGovernance<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(init_if_needed,payer=payer,space=POLICY_SIZE,seeds=[b"policy",MAIN_PROGRAM.as_ref(),governance.market.key().as_ref()],bump)]
    pub policy: Account<'info, Policy>,
    #[account(init_if_needed,payer=payer,space=PoolBinding::SPACE,seeds=[b"source",governance.market.key().as_ref()],bump)]
    pub source: Account<'info, Source>,
    pub system_program: Program<'info, System>,
    /// CHECK: Bound to market.base and the validated base vault's token program.
    pub base_mint: UncheckedAccount<'info>,
}

pub fn bind(
    ctx: Context<BindPumpCross>,
    expected_revision: u64,
    max_age: u32,
    min_wsol_reserve: u64,
    scope_legs: Option<[ScopeLeg; 2]>,
) -> Result<()> {
    let a = ctx.accounts;
    a.governance.authorize()?;
    let registry = atomic_trade::Registry::try_deserialize(
        &mut &a.governance.registry.try_borrow_data()?[..],
    )?;
    require_keys_eq!(
        registry.governor,
        a.governance.operator.key(),
        PricingError::Authority
    );
    require!(
        revision(&a.policy)? == expected_revision,
        PricingError::Revision
    );
    require!(
        (1..=86400).contains(&max_age) && min_wsol_reserve > 0,
        PricingError::Layout
    );
    let market = a.governance.market.try_borrow_data()?;
    let quote = Pubkey::new_from_array(market[72..104].try_into().unwrap());
    let base = a.base_mint.key();
    require!(
        market[40..72] == base.to_bytes() && base != quote && quote != WSOL && base != WSOL,
        PricingError::Layout
    );
    let mint = a.base_mint.try_borrow_data()?;
    require!(
        mint.len() >= 82 && mint[45] == 1 && mint[44] <= 18,
        PricingError::Layout
    );
    let feeds = ctx.remaining_accounts;
    require!(
        feeds.len() == if scope_legs.is_some() { 8 } else { 5 },
        PricingError::Layout
    );
    require_keys_eq!(*a.base_mint.owner, *feeds[1].owner, PricingError::Mark);
    let mut window = PumpWindow::default();
    window.bind(base, mint[44], true, &feeds[..3])?;
    let mut store = Pubkey::default();
    let (kind, scope) = if let Some(legs) = scope_legs {
        let provider = &feeds[7];
        require_keys_eq!(
            provider.key(),
            Pubkey::find_program_address(
                &[b"scope-provider", a.governance.registry.key().as_ref()],
                &crate::ID
            )
            .0,
            PricingError::Authority
        );
        require_keys_eq!(*provider.owner, crate::ID, PricingError::Authority);
        store = ScopeProvider::try_deserialize(&mut &provider.try_borrow_data()?[..])?.store;
        require!(legs[0].stream != legs[1].stream, PricingError::Mark);
        (
            SCOPE,
            ScopeBinding {
                legs,
                mappings: [feeds[5].key(), feeds[6].key()],
            },
        )
    } else {
        (
            DOVES,
            ScopeBinding {
                legs: [ScopeLeg {
                    index: 0,
                    stream: Pubkey::default(),
                }; 2],
                mappings: [Pubkey::default(); 2],
            },
        )
    };
    let binding = PoolBinding {
        scope,
        pool: window.source,
        base_vault: window.base_vault,
        wsol_vault: window.quote_vault,
        quote,
        min_wsol_reserve,
    };
    a.source.set_inner(Source {
        market: a.governance.market.key(),
        base,
        decimals: mint[44],
        kind,
        max_age,
        accounts: [feeds[3].key(), feeds[4].key(), store],
    });
    binding.read(
        &a.source,
        &feeds[..if kind == SCOPE { 7 } else { 5 }],
        Clock::get()?.unix_timestamp,
    )?;
    binding.serialize(
        &mut &mut a.source.to_account_info().try_borrow_mut_data()?[ScopeBinding::OFFSET..],
    )?;
    a.policy.set_inner(Policy {
        main_program: MAIN_PROGRAM,
        market: a.source.market,
        publisher: Pubkey::default(),
        price18: 0,
        observed_at: 0,
    });
    let next = expected_revision
        .checked_add(1)
        .ok_or(PricingError::Revision)?;
    emit!(PumpCrossBound {
        market: a.source.market,
        kind,
        pool: binding.pool,
        feeds: [feeds[3].key(), feeds[4].key()],
        max_age,
        min_wsol_reserve,
        revision: next
    });
    write_revision(&a.policy, next)
}

#[event]
pub struct PumpCrossBound {
    pub market: Pubkey,
    pub kind: u8,
    pub pool: Pubkey,
    pub feeds: [Pubkey; 2],
    pub max_age: u32,
    pub min_wsol_reserve: u64,
    pub revision: u64,
}

// Price the initial publish in the executing bank. The client's next instruction
// joins Registry routing and requires the two marks to be exactly equal.
#[derive(Accounts)]
pub struct BootstrapPumpCross<'info> {
    pub publisher: Signer<'info>,
    /// CHECK: The main program checks the publisher and rejects an already routed market.
    #[account(mut,owner=MAIN_PROGRAM)]
    pub market: UncheckedAccount<'info>,
    #[account(seeds=[b"policy",MAIN_PROGRAM.as_ref(),market.key().as_ref()],bump,
        constraint=policy.market==market.key() && policy.publisher==Pubkey::default() @ PricingError::Authority)]
    pub policy: Account<'info, Policy>,
    #[account(seeds=[b"source",market.key().as_ref()],bump, constraint=source.market==market.key() @ PricingError::Authority)]
    pub source: Account<'info, Source>,
    /// CHECK: Pinned on-chain program; the CPI target cannot be substituted.
    #[account(address=MAIN_PROGRAM,executable)]
    pub main: UncheckedAccount<'info>,
}

pub fn bootstrap(ctx: Context<BootstrapPumpCross>) -> Result<()> {
    let a = ctx.accounts;
    let now = Clock::get()?.unix_timestamp;
    let (price, _) = PoolBinding::load(&a.source.to_account_info())?.read(
        &a.source,
        ctx.remaining_accounts,
        now,
    )?;
    publish_bootstrap(a, price)
}

pub(crate) fn publish_bootstrap(a: &BootstrapPumpCross, price: u128) -> Result<()> {
    use anchor_lang::solana_program::{instruction::Instruction, program::invoke};
    use anchor_lang::InstructionData;
    let market = atomic_trade::Market::try_deserialize(&mut &a.market.try_borrow_data()?[..])?;
    require!(
        market.paused && market.publisher == a.publisher.key() && market.base == a.source.base,
        PricingError::Authority
    );
    let now = Clock::get()?.unix_timestamp;
    let ix = Instruction {
        program_id: MAIN_PROGRAM,
        accounts: vec![
            AccountMeta::new(a.market.key(), false),
            AccountMeta::new_readonly(a.publisher.key(), true),
        ],
        data: atomic_trade::instruction::Publish { price, time: now }.data(),
    };
    invoke(
        &ix,
        &[
            a.market.to_account_info(),
            a.publisher.to_account_info(),
            a.main.to_account_info(),
        ],
    )?;
    Ok(())
}
