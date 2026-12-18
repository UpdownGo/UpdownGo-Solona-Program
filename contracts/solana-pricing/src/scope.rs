use anchor_lang::prelude::*;
use atomic_trade::{Fault, FeedBinding, PricePolicy};
mod wide {
    uint::construct_uint! {pub struct Wide(4);}
}
pub(crate) use wide::Wide;

// Keep validation and integer rounding identical to the existing mainnet markets.
include!("../../solana/src/scope_prices.rs");

pub fn quote_feed() -> Pubkey {
    KLEND
}

pub fn feed_accounts(policy: &PricePolicy) -> Result<[Pubkey; 4]> {
    let numerator = match (policy.numerator.id, policy.numerator.account) {
        (BTC, KLEND) => KLEND_MAP,
        (ETH, HUBBLE) => HUBBLE_MAP,
        _ => return err!(Fault::Price),
    };
    require!(
        policy.denominator.id == USDC && policy.denominator.account == KLEND,
        Fault::Price
    );
    Ok([policy.numerator.account, KLEND, numerator, KLEND_MAP])
}

pub fn cross_sample(policy: &PricePolicy, feeds: &[AccountInfo], now: i64) -> Result<(u128, i64)> {
    let price = cross(policy, feeds, now)?;
    // cross has validated both stream IDs, layouts, timestamps and freshness.
    let timestamp = |feed: &AccountInfo, index: usize| -> Result<i64> {
        let offset = 40 + 56 * index + 24;
        Ok(i64::from_le_bytes(
            feed.try_borrow_data()?[offset..offset + 8]
                .try_into()
                .unwrap(),
        ))
    };
    let numerator_index = if policy.numerator.id == BTC { 172 } else { 240 };
    Ok((
        price,
        timestamp(&feeds[0], numerator_index)?.min(timestamp(&feeds[1], 7)?),
    ))
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, InitSpace)]
pub struct ScopeLeg {
    pub index: u16,
    pub stream: Pubkey,
}

#[derive(AnchorSerialize, AnchorDeserialize, InitSpace)]
pub struct ScopeBinding {
    pub mappings: [Pubkey; 2],
    pub legs: [ScopeLeg; 2],
}

impl ScopeBinding {
    pub const OFFSET: usize = 8 + crate::sources::Source::INIT_SPACE;

    pub fn load(info: &AccountInfo) -> Result<Self> {
        let data = info.try_borrow_data()?;
        let tail = data.get(Self::OFFSET..).ok_or(Fault::Price)?;
        Ok(Self::try_from_slice(tail)?)
    }

    pub fn read(
        &self,
        source: &crate::sources::Source,
        feeds: &[AccountInfo],
        now: i64,
    ) -> Result<(u128, i64)> {
        require!(feeds.len() == 4 && now >= 0, Fault::Price);
        let sample = |side: usize| -> Result<(Wide, i64)> {
            let leg = self.legs[side];
            let idx = usize::from(leg.index);
            let prices = &feeds[side];
            let mapping = &feeds[2 + side];
            require!(idx < 512 && leg.stream != Pubkey::default(), Fault::Price);
            require_keys_eq!(prices.key(), source.accounts[side], Fault::Price);
            require_keys_eq!(mapping.key(), self.mappings[side], Fault::Price);
            require_keys_eq!(*prices.owner, source.accounts[2], Fault::Price);
            require_keys_eq!(*mapping.owner, source.accounts[2], Fault::Price);
            let p = prices.try_borrow_data()?;
            let m = mapping.try_borrow_data()?;
            require!(
                p.len() == 40 + 512 * 56
                    && p[..8] == PRICE_TAG
                    && p[8..40] == mapping.key().to_bytes()
                    && m.len() == 8 + 512 * 58
                    && m[..8] == MAPPING_TAG
                    && m[8 + 32 * idx..40 + 32 * idx] == leg.stream.to_bytes()
                    && m[16392 + idx] == 26,
                Fault::Price
            );
            let start = 40 + 56 * idx;
            let word = |offset| {
                u64::from_le_bytes(p[start + offset..start + offset + 8].try_into().unwrap())
            };
            let (value, exp, time) = (word(0usize), word(8), word(24));
            require!(
                value > 0
                    && exp <= 18
                    && time > 0
                    && time <= now as u64
                    && now as u64 - time <= u64::from(source.max_age),
                Fault::Price
            );
            Ok((
                Wide::from(value) * Wide::from(10u128.pow(18 - exp as u32)),
                time as i64,
            ))
        };
        let (n, nt) = sample(0)?;
        let (d, dt) = sample(1)?;
        let price = n * 1_000_000_000_000_000_000u64 / d;
        require!(
            !price.is_zero() && price < Wide::from(1u128 << 96),
            Fault::Price
        );
        Ok((price.as_u128(), nt.min(dt)))
    }
}
