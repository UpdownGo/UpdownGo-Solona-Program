use super::*;
use crate::{scope::Wide, sources::Source};

pub const DLMM: u8 = 12;
pub const AMM_V4_DOVES: u8 = 13;
pub const DLMM_DOVES: u8 = 14;
const LB: Pubkey = pubkey!("LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo");
const AMM: Pubkey = pubkey!("675kPX9MHTjS2zt1qfr1NYHuzeLXfQM9H24wFSUt1Mp8");
const AMM_AUTHORITY: Pubkey = pubkey!("5Q544fKrFoe6tsEbD7S8EmxGTJYAKtTVhAW5Q5pge4j1");
const TOKEN: Pubkey = pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
mod legacy;
use legacy::{legacy_quote, legacy_route};
const SCALE: u128 = 1_000_000_000_000_000_000;

#[derive(AnchorSerialize, AnchorDeserialize, InitSpace)]
pub struct Depth {
    pub base: u64,
    pub quote: u64,
}
impl Depth {
    const OFFSET: usize = 8 + Source::INIT_SPACE;
    const END: usize = Self::OFFSET + Self::INIT_SPACE;
}

#[derive(AnchorSerialize, AnchorDeserialize, InitSpace)]
pub struct QuoteBinding {
    pub mint: Pubkey,
    pub decimals: u8,
    pub rates: [Pubkey; 2],
}
impl QuoteBinding {
    const END: usize = Depth::END + Self::INIT_SPACE;
    pub fn load(info: &AccountInfo) -> Result<Self> {
        let data = info.try_borrow_data()?;
        match data.len() {
            Depth::END => Ok(legacy_quote()),
            Self::END => Ok(Self::try_from_slice(&data[Depth::END..])?),
            _ => err!(PricingError::Layout),
        }
    }
}

fn word(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}
fn key(data: &[u8], at: usize) -> Pubkey {
    Pubkey::new_from_array(data[at..at + 32].try_into().unwrap())
}

pub fn keys(source: &Source, binding: &QuoteBinding) -> Result<Vec<Pubkey>> {
    match source.kind {
        DLMM => Ok(source.accounts[..2].to_vec()),
        DLMM_DOVES => Ok(source.accounts[..2]
            .iter()
            .chain(binding.rates.iter())
            .copied()
            .collect()),
        AMM_V4_DOVES => Ok(source
            .accounts
            .iter()
            .chain(binding.rates.iter())
            .copied()
            .collect()),
        _ => err!(PricingError::Layout),
    }
}

pub fn active_array(
    source: &Source,
    binding: &QuoteBinding,
    pool: &AccountInfo,
) -> Result<(i32, i64, Pubkey)> {
    let quote = match source.kind {
        DLMM => binding.mint,
        DLMM_DOVES => atomic_trade::WSOL,
        _ => return err!(PricingError::Layout),
    };
    require!(
        pool.key() == source.accounts[0] && *pool.owner == LB,
        PricingError::Authority
    );
    let p = pool.try_borrow_data()?;
    require!(
        p.len() == 904
            && p[..8] == [33, 11, 49, 98, 181, 101, 177, 13]
            && p[82] == 0
            && key(&p, 88) == source.base
            && key(&p, 120) == quote
            && p[80..82] != [0, 0],
        PricingError::Layout
    );
    let id = i32::from_le_bytes(p[76..80].try_into().unwrap());
    let index = i64::from(id.div_euclid(70));
    let address = Pubkey::find_program_address(
        &[b"bin_array", pool.key.as_ref(), &index.to_le_bytes()],
        &LB,
    )
    .0;
    Ok((id, index, address))
}

fn bin_mark(
    source: &Source,
    binding: &QuoteBinding,
    feeds: &[AccountInfo],
    depth: &Depth,
) -> Result<u128> {
    let [pool, array] = feeds else {
        return err!(PricingError::Layout);
    };
    require!(*array.owner == LB, PricingError::Authority);
    let (id, index, address) = active_array(source, binding, pool)?;
    let b = array.try_borrow_data()?;
    require!(
        b.len() == 10136
            && b[..8] == [92, 142, 92, 220, 5, 148, 70, 181]
            && b[8..16] == index.to_le_bytes()
            && key(&b, 24) == pool.key()
            && array.key() == address,
        PricingError::Layout
    );
    let offset = 56 + 144 * (id.rem_euclid(70) as usize);
    // Only count liquidity available at the active bin or within one bin of it.
    let base = u128::from(word(&b, offset))
        + if offset + 144 < b.len() {
            u128::from(word(&b, offset + 144))
        } else {
            0
        };
    let quote = u128::from(word(&b, offset + 8))
        + if offset >= 56 + 144 {
            u128::from(word(&b, offset - 144 + 8))
        } else {
            0
        };
    require!(
        base >= u128::from(depth.base) && quote >= u128::from(depth.quote),
        PricingError::Mark
    );
    // The authenticated Bin stores the DLMM program's Q64.64 price for this bin ID.
    let q64 = u128::from_le_bytes(b[offset + 16..offset + 32].try_into().unwrap());
    let quote_decimals = if source.kind == DLMM {
        u32::from(binding.decimals)
    } else {
        9
    };
    let scale = 10u128.pow(18 + u32::from(source.decimals) - quote_decimals);
    let value = Wide::from(q64) * Wide::from(scale) >> 64;
    checked_mark(value)
}

fn checked_mark(value: Wide) -> Result<u128> {
    require!(
        !value.is_zero() && value < Wide::from(1u128 << 96),
        PricingError::Mark
    );
    Ok(value.as_u128())
}

fn vault(account: &AccountInfo, expected: Pubkey, mint: Pubkey, pnl: u64) -> Result<u64> {
    require!(
        account.key() == expected && *account.owner == TOKEN,
        PricingError::Authority
    );
    let d = account.try_borrow_data()?;
    require!(
        d.len() == 165 && d[108] == 1 && key(&d, 0) == mint && key(&d, 32) == AMM_AUTHORITY,
        PricingError::Layout
    );
    word(&d, 64)
        .checked_sub(pnl)
        .ok_or_else(|| error!(PricingError::Mark))
}

fn ray_mark(
    source: &Source,
    binding: &QuoteBinding,
    feeds: &[AccountInfo],
    depth: &Depth,
    now: i64,
) -> Result<(u128, i64)> {
    let pool = &feeds[0];
    require!(
        pool.key() == source.accounts[0] && *pool.owner == AMM,
        PricingError::Authority
    );
    let p = pool.try_borrow_data()?;
    // SwapOnly status. Reject orderbook-enabled layouts: their effective balances differ.
    require!(
        p.len() == 752
            && word(&p, 0) == 6
            && word(&p, 32) == 9
            && word(&p, 40) == u64::from(source.decimals)
            && key(&p, 400) == atomic_trade::WSOL
            && key(&p, 432) == source.base,
        PricingError::Layout
    );
    let sol = vault(&feeds[1], key(&p, 336), atomic_trade::WSOL, word(&p, 192))?;
    let base = vault(&feeds[2], key(&p, 368), source.base, word(&p, 200))?;
    require!(sol >= depth.quote && base >= depth.base, PricingError::Mark);
    let spot =
        Wide::from(sol) * Wide::from(10u128.pow(9 + u32::from(source.decimals))) / Wide::from(base);
    require!(spot <= Wide::from(u128::MAX), PricingError::Mark);
    let spot = spot.as_u128();
    cross_doves(spot, source, binding, &feeds[3..], now)
}

fn cross_doves(
    spot: u128,
    source: &Source,
    binding: &QuoteBinding,
    feeds: &[AccountInfo],
    now: i64,
) -> Result<(u128, i64)> {
    let (rate, time) = doves::Binding {
        feeds: binding.rates,
        mints: [atomic_trade::WSOL, binding.mint],
        max_age: source.max_age,
    }
    .read(feeds, now)?;
    Ok((
        checked_mark(Wide::from(spot) * Wide::from(rate) / Wide::from(SCALE))?,
        time,
    ))
}

fn value(
    source: &Source,
    binding: &QuoteBinding,
    depth: &Depth,
    feeds: &[AccountInfo],
    now: i64,
) -> Result<(u128, i64)> {
    require!(depth.base > 0 && depth.quote > 0, PricingError::Layout);
    match source.kind {
        DLMM => Ok((bin_mark(source, binding, feeds, depth)?, now)),
        DLMM_DOVES => {
            require!(feeds.len() == 4, PricingError::Layout);
            cross_doves(
                bin_mark(source, binding, &feeds[..2], depth)?,
                source,
                binding,
                &feeds[2..],
                now,
            )
        }
        AMM_V4_DOVES => {
            require!(
                keys(source, binding)?
                    .iter()
                    .eq(feeds.iter().map(|a| a.key)),
                PricingError::Layout
            );
            ray_mark(source, binding, feeds, depth, now)
        }
        _ => err!(PricingError::Layout),
    }
}
pub fn read(
    source: &Source,
    info: &AccountInfo,
    feeds: &[AccountInfo],
    now: i64,
) -> Result<(u128, i64)> {
    let binding = QuoteBinding::load(info)?;
    let data = info.try_borrow_data()?;
    let depth = Depth::try_from_slice(&data[Depth::OFFSET..Depth::END])?;
    value(source, &binding, &depth, feeds, now)
}

#[derive(Accounts)]
pub struct BindDexPool<'info> {
    pub governance: PolicyGovernance<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(init_if_needed,payer=payer,space=POLICY_SIZE,seeds=[b"policy",MAIN_PROGRAM.as_ref(),governance.market.key().as_ref()],bump)]
    pub policy: Account<'info, Policy>,
    #[account(init_if_needed,payer=payer,space=if source.data_len() == QuoteBinding::END { QuoteBinding::END } else { Depth::END },seeds=[b"source",governance.market.key().as_ref()],bump)]
    pub source: Account<'info, Source>,
    pub system_program: Program<'info, System>,
}
pub fn bind(
    ctx: Context<BindDexPool>,
    expected: u64,
    kind: u8,
    age: u32,
    depth: Depth,
    from_market: bool,
) -> Result<()> {
    let a = ctx.accounts;
    a.governance.authorize()?;
    require_keys_eq!(
        key(&a.governance.registry.try_borrow_data()?, 8),
        a.governance.operator.key(),
        PricingError::Authority
    );
    require!(revision(&a.policy)? == expected, PricingError::Revision);
    let market = a.governance.market.try_borrow_data()?;
    let base = key(&market, 40);
    let quote = key(&market, 72);
    let (feeds, decimals, binding) = if from_market {
        let [base_mint, quote_mint, feeds @ ..] = ctx.remaining_accounts else {
            return err!(PricingError::Layout);
        };
        require!(
            base != quote && base != atomic_trade::WSOL,
            PricingError::Layout
        );
        let decimals = mint_decimals(base_mint, base)?;
        let quote_decimals = mint_decimals(quote_mint, quote)?;
        let rates = match (kind, feeds) {
            (DLMM, [_, _]) => [Pubkey::default(); 2],
            (DLMM_DOVES, [_, _, n, d]) | (AMM_V4_DOVES, [_, _, _, n, d]) => {
                require!(
                    quote != atomic_trade::WSOL && n.key() != d.key(),
                    PricingError::Layout
                );
                [n.key(), d.key()]
            }
            _ => return err!(PricingError::Layout),
        };
        (
            feeds,
            decimals,
            QuoteBinding {
                mint: quote,
                decimals: quote_decimals,
                rates,
            },
        )
    } else {
        let binding = legacy_quote();
        let (pool, expected_base, decimals) = legacy_route(kind)?;
        let account = ctx.remaining_accounts.first().ok_or(PricingError::Layout)?;
        require_keys_eq!(account.key(), pool, PricingError::Authority);
        require!(
            base == expected_base
                && quote == binding.mint
                && a.source.to_account_info().data_len() == Depth::END,
            PricingError::Layout
        );
        (ctx.remaining_accounts, decimals, binding)
    };
    let accounts = match kind {
        DLMM | DLMM_DOVES
            if (kind == DLMM && feeds.len() == 2)
                || (kind == DLMM_DOVES && feeds.len() == 4 && (1..=86400).contains(&age)) =>
        {
            [feeds[0].key(), feeds[1].key(), Pubkey::default()]
        }
        AMM_V4_DOVES if feeds.len() == 5 && (1..=86400).contains(&age) => {
            [feeds[0].key(), feeds[1].key(), feeds[2].key()]
        }
        _ => return err!(PricingError::Layout),
    };
    a.source.set_inner(Source {
        market: a.governance.market.key(),
        base,
        decimals,
        kind,
        max_age: age,
        accounts,
    });
    value(
        &a.source,
        &binding,
        &depth,
        feeds,
        Clock::get()?.unix_timestamp,
    )?;
    let info = a.source.to_account_info();
    if from_market {
        if info.data_len() != QuoteBinding::END {
            let rent = Rent::get()?
                .minimum_balance(QuoteBinding::END)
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
            info.resize(QuoteBinding::END)?;
        }
        binding.serialize(&mut &mut info.try_borrow_mut_data()?[Depth::END..])?;
    }
    depth.serialize(&mut &mut info.try_borrow_mut_data()?[Depth::OFFSET..Depth::END])?;
    a.policy.set_inner(Policy {
        main_program: MAIN_PROGRAM,
        market: a.source.market,
        publisher: Pubkey::default(),
        price18: 0,
        observed_at: 0,
    });
    let next = expected.checked_add(1).ok_or(PricingError::Revision)?;
    emit!(DexPoolBoundV1 {
        market: a.source.market,
        pool: accounts[0],
        kind,
        min_base: depth.base,
        min_quote: depth.quote,
        max_age: age,
        revision: next
    });
    write_revision(&a.policy, next)
}
#[event]
pub struct DexPoolBoundV1 {
    pub market: Pubkey,
    pub pool: Pubkey,
    pub kind: u8,
    pub min_base: u64,
    pub min_quote: u64,
    pub max_age: u32,
    pub revision: u64,
}

fn mint_decimals(account: &AccountInfo, expected: Pubkey) -> Result<u8> {
    require_keys_eq!(account.key(), expected, PricingError::Layout);
    let data = account.try_borrow_data()?;
    require!(
        *account.owner == TOKEN && data.len() == 82 && data[45] == 1 && data[44] <= 18,
        PricingError::Layout
    );
    Ok(data[44])
}
