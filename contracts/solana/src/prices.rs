use super::*;
use crate::math::Wide;

#[path = "scope_prices.rs"]
mod scope_prices;

const RECEIVER: Pubkey = pubkey!("rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ");
const PRICE_UPDATE_V2: [u8; 8] = [34, 241, 35, 99, 157, 126, 244, 205];

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Default)]
pub struct FeedBinding {
    pub account: Pubkey,
    pub id: Pubkey,
}
#[account]
pub struct PricePolicy {
    pub numerator: FeedBinding,
    pub denominator: FeedBinding, // Default account denotes a directly quoted pair.
    pub max_age: u32,
    pub max_conf_bps: u16,
}
#[derive(Accounts)]
pub struct SetPricePolicy<'info> {
    pub control: Control<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(init_if_needed,payer=payer,space=8+128+6,seeds=[b"prices",control.market.key().as_ref()],bump)]
    pub policy: Account<'info, PricePolicy>,
    pub system_program: Program<'info, System>,
}

// Stable Borsh layout of Pyth Receiver PriceUpdateV2, after its Anchor discriminator.
#[allow(dead_code)]
#[derive(AnchorDeserialize)]
#[cfg_attr(test, derive(AnchorSerialize))]
enum Verification {
    Partial { num_signatures: u8 },
    Full,
}
#[allow(dead_code)]
#[derive(AnchorDeserialize)]
#[cfg_attr(test, derive(AnchorSerialize))]
struct PriceUpdate {
    authority: Pubkey,
    verification: Verification,
    feed: Pubkey,
    price: i64,
    confidence: u64,
    exponent: i32,
    published: i64,
    previous: i64,
    ema: i64,
    ema_confidence: u64,
    posted_slot: u64,
}
impl PricePolicy {
    fn sample(&self, binding: FeedBinding, account: &AccountInfo, now: i64) -> Result<Wide> {
        require_keys_eq!(account.key(), binding.account, Fault::Price);
        // A Devnet binding uses the transmissions account as its feed ID.
        if crate::ID == pubkey!("9xnbrgUywa59i7JFES2nJtrCaU3Za8nZZCxpa38hi1KD")
            && binding.id == binding.account
            && [
                pubkey!("6PxBx93S8x3tno1TsFZwT5VqP8drrRCbCXygEXYNkFJe"),
                pubkey!("669U43LNHx7LsVj95uYksnhXUfWKDsdzVqev3V4Jpw3P"),
                pubkey!("2EmfL3MqL3YHABudGNmajjCpR13NNEn9Y4LWxbDm6SwR"),
            ]
            .contains(&binding.account)
        {
            require_keys_eq!(
                *account.owner,
                pubkey!("HEvSKofvBgfaexv23kMabbYqxasxU3mQ4ibBMEmJWHny"),
                Fault::Price
            );
            let answer = devnet_chainlink_answer(
                &account.try_borrow_data()?,
                now,
                self.max_age.min(86_400),
            )?;
            return Ok(Wide::from(answer) * Wide::from(10_000_000_000u64));
        }
        require_keys_eq!(*account.owner, RECEIVER, Fault::Price);
        let data = account.try_borrow_data()?;
        require!(data.starts_with(&PRICE_UPDATE_V2), Fault::Price);
        let update = PriceUpdate::deserialize(&mut &data[8..]).map_err(|_| Fault::Price)?;
        require!(
            matches!(update.verification, Verification::Full)
                && update.feed == binding.id
                && update.price > 0,
            Fault::Price
        );
        require!(
            update.published > 0
                && update.published <= now
                && now - update.published <= i64::from(self.max_age),
            Fault::Price
        );
        require!(
            u128::from(update.confidence) * 10000
                <= (update.price as u128) * u128::from(self.max_conf_bps),
            Fault::Price
        );
        require!((-18..=18).contains(&update.exponent), Fault::Price);
        Ok(Wide::from(update.price as u64) * Wide::from(10u128.pow((18 + update.exponent) as u32)))
    }
}
pub fn mark(market: &Account<Market>, accounts: &[AccountInfo], now: i64) -> Result<u128> {
    let registry = routing_registry(&market.to_account_info().try_borrow_data()?)?;
    if let Some(registry) = registry {
        let [config, program, market_info, policy, feeds @ ..] = accounts else {
            return err!(Fault::Price);
        };
        require_keys_eq!(market_info.key(), market.key(), Fault::Price);
        require_keys_eq!(*config.owner, crate::ID, Fault::Price);
        let expected = Pubkey::find_program_address(&[b"registry-pricing", registry.as_ref()], &crate::ID).0;
        require_keys_eq!(config.key(), expected, Fault::Price);
        let pricing = RegistryPricing::try_deserialize(&mut &config.try_borrow_data()?[..])?;
        require_keys_eq!(pricing.registry, registry, Fault::Price);
        require_keys_eq!(program.key(), pricing.price_program, Fault::Price);
        require!(program.executable, Fault::Price);
        let expected = Pubkey::find_program_address(&[b"policy", crate::ID.as_ref(), market.key().as_ref()], program.key).0;
        require_keys_eq!(policy.key(), expected, Fault::Price);
        require_keys_eq!(*policy.owner, program.key(), Fault::Price);
        return registry::invoke_mark(market_info, policy, program, feeds, now);
    }
    if !market.external_prices {
        market.fresh(now)?;
        return Ok(market.price);
    }
    let (config, feeds) = accounts.split_first().ok_or(Fault::Price)?;
    if market.pump_prices {
        let expected =
            Pubkey::find_program_address(&[b"pump", market.key().as_ref()], &crate::ID).0;
        require_keys_eq!(config.key(), expected, Fault::Price);
        require_keys_eq!(*config.owner, crate::ID, Fault::Price);
        let window = PumpWindow::try_deserialize(&mut &config.try_borrow_data()?[..])?;
        return window.execution_price(market.base, feeds, now);
    }
    let expected = Pubkey::find_program_address(&[b"prices", market.key().as_ref()], &crate::ID).0;
    require_keys_eq!(config.key(), expected, Fault::Price);
    require_keys_eq!(*config.owner, crate::ID, Fault::Price);
    let policy = PricePolicy::try_deserialize(&mut &config.try_borrow_data()?[..])?;
    policy.read(feeds, now)
}
impl PricePolicy {
    fn read(&self, feeds: &[AccountInfo], now: i64) -> Result<u128> {
        if crate::ID == pubkey!("7aoTmNjT8irQ5sFwjQQ6LezDjsUFrnCXCt8ynzJVP3zV")
            && scope_prices::selected(self.numerator)
        {
            return scope_prices::cross(self, feeds, now);
        }
        let direct = self.denominator.account == Pubkey::default();
        require!(feeds.len() == if direct { 1 } else { 2 }, Fault::Price);
        let mut value = self.sample(self.numerator, &feeds[0], now)?;
        if !direct {
            value = value * 1_000_000_000_000_000_000u64
                / self.sample(self.denominator, &feeds[1], now)?;
        }
        require!(
            !value.is_zero() && value < Wide::from(1u128 << 96),
            Fault::Price
        );
        Ok(value.as_u128())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn feed(id: Pubkey, price: i64, exponent: i32) -> PriceUpdate {
        PriceUpdate {
            authority: Pubkey::default(),
            verification: Verification::Full,
            feed: id,
            price,
            confidence: 1,
            exponent,
            published: 100,
            previous: 99,
            ema: 0,
            ema_confidence: 0,
            posted_slot: 1,
        }
    }
    fn account(binding: FeedBinding, owner: Pubkey, update: PriceUpdate) -> AccountInfo<'static> {
        let mut data = PRICE_UPDATE_V2.to_vec();
        update.serialize(&mut data).unwrap();
        AccountInfo::new(
            Box::leak(Box::new(binding.account)),
            false,
            false,
            Box::leak(Box::new(1)),
            Box::leak(data.into_boxed_slice()),
            Box::leak(Box::new(owner)),
            false,
            0,
        )
    }
    #[test]
    fn governed_feed_pair_and_checks() {
        let a = FeedBinding {
            account: Pubkey::new_unique(),
            id: Pubkey::new_unique(),
        };
        let b = FeedBinding {
            account: Pubkey::new_unique(),
            id: Pubkey::new_unique(),
        };
        let mut policy = PricePolicy {
            numerator: a,
            denominator: b,
            max_age: 60,
            max_conf_bps: 100,
        };
        let x = account(a, RECEIVER, feed(a.id, 20000, -2));
        let y = account(b, RECEIVER, feed(b.id, 4000, -3));
        assert_eq!(
            policy.read(&[x.clone(), y.clone()], 160).unwrap(),
            50 * 10u128.pow(18)
        );
        assert!(policy.read(&[y, x.clone()], 100).is_err());
        policy.denominator = FeedBinding::default();
        assert!(policy.read(&[x.clone()], 161).is_err());
        assert!(policy.read(&[x], 99).is_err());
        for (owner, update) in [
            (Pubkey::new_unique(), feed(a.id, 20000, -2)),
            (RECEIVER, feed(b.id, 20000, -2)),
            (
                RECEIVER,
                PriceUpdate {
                    verification: Verification::Partial { num_signatures: 13 },
                    ..feed(a.id, 20000, -2)
                },
            ),
            (
                RECEIVER,
                PriceUpdate {
                    confidence: 201,
                    ..feed(a.id, 20000, -2)
                },
            ),
            (RECEIVER, feed(a.id, -1, -2)),
        ] {
            assert!(policy.read(&[account(a, owner, update)], 100).is_err());
        }
    }
}

// Store v2 header followed by the live ring of 48-byte transmissions.
fn devnet_chainlink_answer(data: &[u8], now: i64, max_age: u32) -> Result<u128> {
    devnet_chainlink_sample(data, now, max_age).map(|(answer, _)| answer)
}

pub fn devnet_chainlink_sample(data: &[u8], now: i64, max_age: u32) -> Result<(u128, i64)> {
    require!(
        data.len() >= 248
            && data[..8] == [96, 179, 69, 66, 128, 129, 73, 117]
            && data[8] == 2
            && data[138] == 8,
        Fault::Price
    );
    let word = |at| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
    require!(
        data[9] == 0 || (data[9] == 1 && word(139) == 0),
        Fault::Price
    );
    let length = word(148) as usize;
    let cursor = word(152) as usize;
    require!(
        word(143) > 0 && cursor < length && length <= (data.len() - 200) / 48,
        Fault::Price
    );
    let offset = 200 + 48 * (if cursor == 0 { length - 1 } else { cursor - 1 });
    let published = i64::from(word(offset + 8));
    require!(
        published > 0 && published <= now && now - published <= i64::from(max_age),
        Fault::Price
    );
    let answer = i128::from_le_bytes(data[offset + 16..offset + 32].try_into().unwrap());
    require!(answer > 0 && answer <= i128::from(i64::MAX), Fault::Price);
    Ok((answer as u128, published))
}

#[cfg(test)]
#[test]
fn devnet_chainlink_checks_freshness_and_flag_configuration() {
    let mut data = vec![0u8; 248];
    data[..8].copy_from_slice(
        &anchor_lang::solana_program::hash::hash(b"account:Transmissions").to_bytes()[..8],
    );
    data[8] = 2;
    data[9] = 1;
    data[138] = 8;
    data[143] = 1;
    data[148] = 1;
    data[208..212].copy_from_slice(&100u32.to_le_bytes());
    data[216..232].copy_from_slice(&42i128.to_le_bytes());
    assert_eq!(devnet_chainlink_answer(&data, 101, 10).unwrap(), 42);
    assert!(devnet_chainlink_answer(&data, 111, 10).is_err());
    assert!(devnet_chainlink_answer(&data, 99, 10).is_err());
    data[139] = 1;
    assert!(devnet_chainlink_answer(&data, 101, 10).is_err());
}

const ROUTED_MARKET_LEN: usize = MARKET_BASE + ITEM_BYTES + 33;

pub fn routing_registry(data: &[u8]) -> Result<Option<Pubkey>> {
    let offset = MARKET_BASE + ITEM_BYTES;
    let data = if data.len() == hooks::SIZE {
        if data[offset..ROUTED_MARKET_LEN].iter().all(|&b| b == 0) { return Ok(None); }
        &data[..ROUTED_MARKET_LEN]
    } else { data };
    if data.len() == MARKET_BASE || data.len() == offset {
        return Ok(None);
    }
    require!(data.len() == ROUTED_MARKET_LEN && data[offset] == 1, Fault::Price);
    let key = Pubkey::new_from_array(data[offset + 1..].try_into().map_err(|_| Fault::Price)?);
    require_keys_neq!(key, Pubkey::default(), Fault::Price);
    Ok(Some(key))
}

#[test]
fn migrated_market_requires_its_registry_and_recognized_layout() {
    for size in [MARKET_BASE, MARKET_BASE + ITEM_BYTES] {
        assert!(routing_registry(&vec![0; size]).unwrap().is_none());
    }
    let registry = Pubkey::new_unique();
    let mut data = vec![0; ROUTED_MARKET_LEN];
    let offset = MARKET_BASE + ITEM_BYTES;
    data[offset] = 1;
    data[offset + 1..ROUTED_MARKET_LEN].copy_from_slice(registry.as_ref());
    assert_eq!(routing_registry(&data).unwrap(), Some(registry));
    data[offset] = 2;
    assert!(routing_registry(&data).is_err());
    assert!(routing_registry(&data[..data.len()-1]).is_err());
}

#[derive(Accounts)]
pub struct MigrateMarketPricing<'info> {
    pub control: Control<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[event]
pub struct MarketPricingMigratedV1 {
    pub market: Pubkey,
    pub registry: Pubkey,
    pub price_program: Pubkey,
    pub price18: u128,
}

pub fn migrate_pricing<'info>(
    accounts: &MigrateMarketPricing<'info>,
    remaining: &[AccountInfo<'info>],
    legacy_accounts: u8,
) -> Result<()> {
    let control = &accounts.control;
    require_keys_eq!(control.signer.key(), control.registry.governor, Fault::Denied);
    let market = &control.market;
    let info = market.to_account_info();
    let registry = control.registry.key();
    if let Some(bound) = routing_registry(&info.try_borrow_data()?)? {
        require_keys_eq!(bound, registry, Fault::Denied);
        return Ok(());
    }
    let count = usize::from(legacy_accounts);
    require!(count <= remaining.len(), Fault::Price);
    let (old, new) = remaining.split_at(count);
    let now = Clock::get()?.unix_timestamp;
    let previous = mark(market, old, now)?;
    let size = info.data_len();
    let rent = Rent::get()?.minimum_balance(ROUTED_MARKET_LEN).saturating_sub(info.lamports());
    if rent > 0 {
        anchor_lang::system_program::transfer(CpiContext::new(accounts.system_program.to_account_info(),
            anchor_lang::system_program::Transfer {
                from: accounts.payer.to_account_info(), to: info.clone(),
            }), rent)?;
    }
    if size != hooks::SIZE { info.resize(ROUTED_MARKET_LEN)?; }
    {
        let mut data = info.try_borrow_mut_data()?;
        if size == MARKET_BASE {
            let mut items = ItemSplits { version: 1, ..Default::default() };
            if market.split_override {
                items.mask = 7;
                items.splits = [market.fee_split; 3];
            }
            items.serialize(&mut &mut data[MARKET_BASE..])?;
        }
        let offset = MARKET_BASE + ITEM_BYTES;
        data[offset] = 1;
        data[offset + 1..ROUTED_MARKET_LEN].copy_from_slice(registry.as_ref());
    }
    // A failed read or unequal mark rolls back both the rent transfer and mode change.
    let current = mark(market, new, now)?;
    require!(current == previous, Fault::Price);
    emit!(MarketPricingMigratedV1 {
        market: market.key(), registry, price_program: new[1].key(), price18: current,
    });
    Ok(())
}
