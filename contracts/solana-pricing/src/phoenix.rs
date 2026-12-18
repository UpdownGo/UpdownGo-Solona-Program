// Phoenix layout pinned to rise-public d0d118d9, rust/accounts/src/perp_asset_map.
use super::*;
use crate::sources::Source;

pub const KIND: u8 = 15;
pub const MARK_KIND: u8 = 16;

pub fn is_equity(kind: u8) -> bool {
    matches!(kind, KIND | MARK_KIND)
}

// A negative publisher timestamp is reserved in this new automatic policy.
// set_policy_v1 has no Source account, so the policy itself must prevent a manual override.
pub const AUTOMATIC_ONLY: i64 = -15;
const PHOENIX: Pubkey = pubkey!("EtrnLzgbS7nMMy5fbD42kXiUzGg8XQzJ972Xtk1cjWih");
const MAP: Pubkey = pubkey!("2nHGAaEw3D5dd4hVueaUNoygkQFmoeKqRQWnSPqSMFUC");
const QUOTE_FEED: Pubkey = pubkey!("6Jp2xZUTWdDD2ZyUPRzeMdc6AFQ5K3pFgZxk2EijfjnM");
const USDC: Pubkey = pubkey!("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
const OFFSET: usize = 8 + Source::INIT_SPACE;

#[derive(AnchorSerialize, AnchorDeserialize, InitSpace, Clone, PartialEq, Eq)]
pub struct PhoenixTerms {
    pub asset_id: u32,
    pub symbol: [u8; 16],
    pub map_index: u16,
    pub tick_size: u64,
    pub lot_decimals: i8,
    pub reporters: [[u8; 32]; 5],
    pub max_slots: u32,
    pub spread_bps: u16,
    pub depeg_bps: u16,
    pub session_start: i64,
    pub session_end: i64,
    pub min_ticks: u64,
    pub max_ticks: u64,
}

fn word(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

fn median_ticks(
    metadata: &[u8],
    slot: u64,
    now: i64,
    age: u32,
    slots: u32,
    spread: u16,
    keys: &[[u8; 32]; 5],
) -> Result<(u64, i64)> {
    let mut ticks = [0u64; 5];
    let mut oldest = now;
    for (i, key) in keys.iter().enumerate() {
        let report = 608 + i * 40;
        require!(
            metadata[report..report + 32] == key[..] && *key != [0; 32] && !keys[..i].contains(key),
            PricingError::Mark
        );
        let published_slot = word(metadata, 32 + i * 16);
        let time_ms = word(metadata, 848 + i * 8);
        let time = (time_ms / 1000) as i64;
        require!(
            time > 0
                && time <= now
                && now - time <= i64::from(age)
                && published_slot > 0
                && slot
                    .checked_sub(published_slot)
                    .is_some_and(|delta| delta <= u64::from(slots)),
            PricingError::Mark
        );
        oldest = oldest.min(time);
        ticks[i] = word(metadata, 40 + i * 16);
    }
    ticks.sort_unstable();
    require!(
        ticks[0] > 0
            && u128::from(ticks[4] - ticks[0]) * 10000 <= u128::from(ticks[2]) * u128::from(spread),
        PricingError::Mark
    );
    Ok((ticks[2], oldest))
}

impl PhoenixTerms {
    fn continuous(&self) -> bool {
        self.session_start == 0 && self.session_end == 0
    }

    pub fn load(info: &AccountInfo) -> Result<Self> {
        Self::try_from_slice(
            info.try_borrow_data()?
                .get(OFFSET..)
                .ok_or(PricingError::Layout)?,
        )
        .map_err(|_| error!(PricingError::Layout))
    }
    pub fn read(
        &self,
        source: &Source,
        feeds: &[AccountInfo],
        clock: &Clock,
    ) -> Result<(u128, i64)> {
        let (map, book, quote) = match (source.kind, feeds) {
            (KIND, [map, book, quote]) => (map, Some(book), quote),
            (MARK_KIND, [map, quote]) => (map, None, quote),
            _ => return err!(PricingError::Layout),
        };
        require!(
            source.accounts == feed_keys(source.kind, feeds)?
                && map.key() == MAP
                && quote.key() == QUOTE_FEED
                && map.owner == &PHOENIX
                && quote.owner == &super::doves::OWNER,
            PricingError::Authority
        );
        let m = map.try_borrow_data()?;
        let q = quote.try_borrow_data()?;
        let now = clock.unix_timestamp;
        require!(
            self.continuous() || (self.session_start <= now && now < self.session_end),
            PricingError::Mark
        );
        require!(
            m.len() == 1622064
                && m[..8] == [142, 54, 115, 223, 124, 239, 108, 38]
                && word(&m, 40) == 1024
                && q.len() == 394
                && q[..8] == super::doves::TAG
                && q[8..40] == USDC.to_bytes()
                && q[176] == 248,
            PricingError::Layout
        );
        let used = u32::from_le_bytes(m[32..36].try_into().unwrap());
        require!(
            used <= 1024 && u32::from(self.map_index) < used,
            PricingError::Layout
        );
        let start = 48 + usize::from(self.map_index) * 1584;
        let e = &m[start + 16..start + 1584];
        let id = u32::from(u16::from_le_bytes(e[944..946].try_into().unwrap()))
            | (u32::from(u16::from_le_bytes(e[948..950].try_into().unwrap())) << 16);
        require!(
            e[1450] == 0
                && e[1567] == 0
                && e[1456] & !8 == 1
                && id == self.asset_id
                && m[start..start + 16] == self.symbol
                && word(e, 936) == self.tick_size
                && e[946] as i8 == self.lot_decimals,
            PricingError::Layout
        );
        if let Some(book) = book {
            require!(book.owner == &PHOENIX, PricingError::Authority);
            let b = book.try_borrow_data()?;
            require!(
                b.len() == 1185216
                    && b[..8] == [65, 1, 40, 241, 166, 14, 86, 188]
                    && b[8] == 1
                    && e[904..936] == book.key().to_bytes()
                    && b[32..36] == id.to_le_bytes()
                    && b[40..56] == self.symbol
                    && word(&b, 56) == self.tick_size
                    && b[9] as i8 == self.lot_decimals,
                PricingError::Layout
            );
        }
        // Preserve the external-session, reporter and dispersion guards. The
        // Mark has a slot only, so observed_at still uses the oldest input.
        let (spot, t) = median_ticks(
            e,
            clock.slot,
            now,
            source.max_age,
            self.max_slots,
            self.spread_bps,
            &self.reporters,
        )?;
        let ticks = if source.kind == MARK_KIND {
            let at = word(e, 16);
            require!(
                at != 0
                    && clock
                        .slot
                        .checked_sub(at)
                        .is_some_and(|n| n <= u64::from(self.max_slots)),
                PricingError::Mark
            );
            word(e, 24)
        } else {
            spot
        };
        let range = self.min_ticks..=self.max_ticks;
        require!(
            range.contains(&spot) && range.contains(&ticks),
            PricingError::Mark
        );
        let rate = word(&q, 168);
        let qt = i64::from_le_bytes(q[177..185].try_into().unwrap());
        require!(
            qt >= self.session_start
                && t >= self.session_start
                && qt > 0
                && qt <= now
                && now - qt <= i64::from(source.max_age)
                && rate > 0
                && rate.abs_diff(100_000_000) <= u64::from(self.depeg_bps) * 10_000,
            PricingError::Mark
        );
        // Phoenix quote lots have six decimals and Doves USD has eight.
        let scale = 10u128
            .checked_pow(
                (20 + i32::from(self.lot_decimals))
                    .try_into()
                    .map_err(|_| PricingError::Mark)?,
            )
            .ok_or(PricingError::Mark)?;
        let price = u128::from(ticks)
            .checked_mul(u128::from(self.tick_size))
            .and_then(|x| x.checked_mul(scale))
            .ok_or(PricingError::Mark)?
            / u128::from(rate);
        require!((1..(1u128 << 96)).contains(&price), PricingError::Mark);
        Ok((price, t.min(qt)))
    }
}

#[derive(Accounts)]
pub struct BindPhoenix<'info> {
    pub governance: PolicyGovernance<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(init_if_needed,payer=payer,space=POLICY_SIZE,seeds=[b"policy",MAIN_PROGRAM.as_ref(),governance.market.key().as_ref()],bump)]
    pub policy: Account<'info, Policy>,
    #[account(init_if_needed,payer=payer,space=OFFSET+PhoenixTerms::INIT_SPACE,seeds=[b"source",governance.market.key().as_ref()],bump)]
    pub source: Account<'info, Source>,
    pub system_program: Program<'info, System>,
}

fn feed_keys(kind: u8, feeds: &[AccountInfo]) -> Result<[Pubkey; 3]> {
    match (kind, feeds) {
        (KIND, [_, book, _]) => Ok([MAP, book.key(), QUOTE_FEED]),
        (MARK_KIND, [_, _]) => Ok([MAP, QUOTE_FEED, Pubkey::default()]),
        _ => err!(PricingError::Layout),
    }
}

pub fn bind(
    kind: u8,
    ctx: Context<BindPhoenix>,
    expected: u64,
    max_age: u32,
    terms: PhoenixTerms,
) -> Result<()> {
    let a = ctx.accounts;
    a.governance
        .authorize_market(kind == MARK_KIND && expected != 0)?;
    require!(
        a.governance.registry.try_borrow_data()?[8..40] == a.governance.operator.key().to_bytes(),
        PricingError::Authority
    );
    require!(revision(&a.policy)? == expected, PricingError::Revision);
    let market = a.governance.market.try_borrow_data()?;
    let base = Pubkey::new_from_array(market[40..72].try_into().unwrap());
    require!(
        market[72..104] == USDC.to_bytes()
            && base != USDC
            && (1..=86_400).contains(&max_age)
            && (1..=216_000).contains(&terms.max_slots)
            && (1..=10000).contains(&terms.spread_bps)
            && (1..10000).contains(&terms.depeg_bps)
            && terms.min_ticks > 0
            && terms.max_ticks >= terms.min_ticks
            && (terms.continuous()
                || (terms.session_start > 0
                    && terms
                        .session_end
                        .checked_sub(terms.session_start)
                        .is_some_and(|n| (1..=23400).contains(&n)))),
        PricingError::Layout
    );
    let symbol_len = terms.symbol.iter().position(|v| *v == 0).unwrap_or(16);
    require!(
        symbol_len > 0
            && terms.symbol[symbol_len..].iter().all(|v| *v == 0)
            && anchor_lang::solana_program::hash::hashv(&[
                b"AtomicTrade:asset:",
                &terms.symbol[..symbol_len]
            ])
            .to_bytes()
                == base.to_bytes(),
        PricingError::Layout
    );
    let accounts = feed_keys(kind, ctx.remaining_accounts)?;
    let info = a.source.to_account_info();
    if a.source.kind == 0 {
        require!(
            expected == 0
                && market.len() != 318
                && market[169] == 1
                && market[104..136] == a.governance.operator.key().to_bytes()
                && a.policy.market == Pubkey::default(),
            PricingError::Layout
        );
    } else {
        require!(
            a.source.kind == kind
                && a.source.accounts == accounts
                && a.policy.publisher == Pubkey::default(),
            PricingError::Layout
        );
        let old = PhoenixTerms::load(&info)?;
        require!(
            old.asset_id == terms.asset_id
                && old.symbol == terms.symbol
                && old.tick_size == terms.tick_size
                && old.lot_decimals == terms.lot_decimals,
            PricingError::Layout
        );
    }
    a.source.set_inner(Source {
        market: a.governance.market.key(),
        base,
        kind,
        decimals: 6,
        max_age,
        accounts,
    });
    terms.read(&a.source, ctx.remaining_accounts, &Clock::get()?)?;
    terms.serialize(&mut &mut info.try_borrow_mut_data()?[OFFSET..])?;
    a.policy.set_inner(Policy {
        market: a.source.market,
        main_program: MAIN_PROGRAM,
        publisher: Pubkey::default(),
        price18: 0,
        observed_at: AUTOMATIC_ONLY,
    });
    write_revision(
        &a.policy,
        expected.checked_add(1).ok_or(PricingError::Revision)?,
    )
}

// Preserve the serialized terms and the market's financial state. The
// governor can change only the feed tuple and kind, once, at this revision.
pub fn migrate(ctx: Context<SetSupplyGuard>, expected: u64) -> Result<()> {
    let a = ctx.accounts;
    a.governance.authorize_market(true)?;
    require!(
        a.governance.registry.try_borrow_data()?[8..40] == a.governance.operator.key().to_bytes(),
        PricingError::Authority
    );
    require!(
        expected != 0 && revision(&a.policy)? == expected,
        PricingError::Revision
    );
    let market = a.governance.market.try_borrow_data()?;
    let s = &mut a.source;
    require!(
        a.policy.main_program == MAIN_PROGRAM
            && a.policy.observed_at == AUTOMATIC_ONLY
            && a.policy.price18 == 0
            && s.kind == KIND
            && s.decimals == 6
            && s.accounts[0] == MAP
            && s.accounts[1] != Pubkey::default()
            && s.accounts[2] == QUOTE_FEED
            && market[40..72] == s.base.to_bytes()
            && market[72..104] == USDC.to_bytes(),
        PricingError::Layout
    );
    let terms = PhoenixTerms::load(&s.to_account_info())?;
    s.kind = MARK_KIND;
    s.accounts = feed_keys(MARK_KIND, ctx.remaining_accounts)?;
    terms.read(s, ctx.remaining_accounts, &Clock::get()?)?;
    write_revision(
        &a.policy,
        expected.checked_add(1).ok_or(PricingError::Revision)?,
    )
}

// Return only the ranges needed to seed accountSubscribe in the same
// bank as mark_price. Do not add logs to trades or existing public methods.
pub fn snapshot(kind: u8, a: &ReadMark, feeds: &[AccountInfo]) -> Result<()> {
    let (info, map, book, accounts) = match (kind, feeds) {
        (MARK_KIND, [info, map]) => (info, map, None, [MAP, QUOTE_FEED, Pubkey::default()]),
        (KIND, [info, map, book]) => (info, map, Some(book), [MAP, book.key(), QUOTE_FEED]),
        _ => return err!(PricingError::Layout),
    };
    let market = a.market.key();
    let source = Source::load(info, market)?;
    require!(
        a.market.owner == &MAIN_PROGRAM
            && a.policy.publisher == Pubkey::default()
            && source.kind == kind
            && source.accounts == accounts
            && map.key() == MAP
            && map.owner == &PHOENIX
            && !map.executable,
        PricingError::Authority
    );
    let index = PhoenixTerms::load(info)?.map_index;
    let data = map.try_borrow_data()?;
    require!(index < 1024 && data.len() == 1622064, PricingError::Layout);
    let start = 48 + usize::from(index) * 1584;
    let entry = &data[start..start + 1584];
    if let Some(book) = book {
        require!(
            book.owner == &PHOENIX && !book.executable && entry[920..952] == book.key().to_bytes(),
            PricingError::Authority
        );
        let b = book.try_borrow_data()?;
        require!(
            b.len() == 1185216 && b[..8] == [65, 1, 40, 241, 166, 14, 86, 188],
            PricingError::Layout
        );
        anchor_lang::solana_program::log::sol_log_data(&[
            b"PhoenixEquitySnapshotV1",
            market.as_ref(),
            &index.to_le_bytes(),
            &data[..48],
            entry,
            &b[..64],
        ]);
    } else {
        anchor_lang::solana_program::log::sol_log_data(&[
            b"PhoenixSnapshotV1",
            market.as_ref(),
            &index.to_le_bytes(),
            &data[..48],
            entry,
        ]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frozen_external_spot_reports() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let snapshot: serde_json::Value =
            serde_json::from_str(include_str!("../../../spec/fixtures/phoenix-equity.json"))
                .unwrap();
        for (name, median) in [("nvda", 13404), ("ant", 11712), ("mu", 6967)] {
            let entry = STANDARD
                .decode(snapshot["slices"][name].as_str().unwrap())
                .unwrap();
            let metadata = &entry[16..];
            let keys =
                std::array::from_fn(|i| metadata[608 + i * 40..640 + i * 40].try_into().unwrap());
            assert_eq!(
                median_ticks(metadata, 478899627, 1796713230, 30, 40, 100, &keys).unwrap(),
                (median, 1796713227)
            );
            assert!(median_ticks(metadata, 478899727, 1796713230, 30, 40, 100, &keys).is_err());
        }
    }
}
