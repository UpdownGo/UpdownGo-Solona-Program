use super::*;
use crate::math::Wide;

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
