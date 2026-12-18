// Kamino Scope's published Chainlink V3 stream entries on Solana mainnet.
use super::*;
const OWNER: Pubkey = pubkey!("HFn8GnPADiny6XqUoWE8uRPPxb29ikn4yTuPa9MF2fWJ");
const KLEND: Pubkey = pubkey!("3t4JZcueEzTbVP6kLxXrL3VpWx45jDer4eqysweBchNH");
const HUBBLE: Pubkey = pubkey!("3NJYftD5sjVfxSnUdZ1wVML8f3aC6mp1CXCL6L7TnU8C");
const KLEND_MAP: Pubkey = pubkey!("4zh6bmb77qX2CL7t5AJYCqa6YqFafbz3QJNeFvZjLowg");
const HUBBLE_MAP: Pubkey = pubkey!("Chpu5ZgfWX5ZzVpUx9Xvv4WPM75Xd7zPJNDPsFnCpLpk");
const BTC: Pubkey = pubkey!("14CUCU7nzYBAyBzfYqv5gTMy4WeBEYHzJMShRq3cez3");
const ETH: Pubkey = pubkey!("13zYoj5QEwisVa2HMX3c3HAfogqFWhzbeqAnuY2gxU8");
const USDC: Pubkey = pubkey!("149eGQvrtmymuPsmd3EhYzYVboeAvDRx4cS3MExZuMj");

pub fn selected(binding: FeedBinding) -> bool {
    binding.account == KLEND || binding.account == HUBBLE
}

fn sample(
    binding: FeedBinding,
    price: &AccountInfo,
    mapping: &AccountInfo,
    now: i64,
    age: u32,
) -> Result<Wide> {
    let (index, expected_prices, expected_map) = match binding.id {
        BTC => (172, KLEND, KLEND_MAP),
        ETH => (240, HUBBLE, HUBBLE_MAP),
        USDC => (7, KLEND, KLEND_MAP),
        _ => return err!(Fault::Price),
    };
    require!(
        binding.account == expected_prices
            && price.key() == expected_prices
            && mapping.key() == expected_map
            && *price.owner == OWNER
            && *mapping.owner == OWNER,
        Fault::Price
    );
    let p = price.try_borrow_data()?;
    let m = mapping.try_borrow_data()?;
    require!(
        p.len() == 40 + 512 * 56 && m.len() == 8 + 512 * 58,
        Fault::Price
    );
    require!(
        p[..8] == PRICE_TAG && m[..8] == MAPPING_TAG && p[8..40] == expected_map.to_bytes(),
        Fault::Price
    );
    let stream = 8 + 32 * index;
    require!(
        m[stream..stream + 32] == binding.id.to_bytes() && m[16392 + index] == 26,
        Fault::Price
    );
    let entry = 40 + 56 * index;
    let word = |at| u64::from_le_bytes(p[at..at + 8].try_into().unwrap());
    let value = word(entry);
    let exp = word(entry + 8);
    let ts = word(entry + 24);
    require!(
        value > 0
            && exp <= 18
            && now >= 0
            && ts > 0
            && ts <= now as u64
            && now as u64 - ts <= u64::from(age.min(86400)),
        Fault::Price
    );
    Ok(Wide::from(value) * Wide::from(10u128.pow(18 - exp as u32)))
}

pub fn cross(policy: &PricePolicy, feeds: &[AccountInfo], now: i64) -> Result<u128> {
    require!(
        feeds.len() == 4
            && (policy.numerator.id == BTC || policy.numerator.id == ETH)
            && policy.denominator.id == USDC,
        Fault::Price
    );
    let n = sample(policy.numerator, &feeds[0], &feeds[2], now, policy.max_age)?;
    let d = sample(
        policy.denominator,
        &feeds[1],
        &feeds[3],
        now,
        policy.max_age,
    )?;
    let result = n * 1_000_000_000_000_000_000u64 / d;
    require!(
        !result.is_zero() && result < Wide::from(1u128 << 96),
        Fault::Price
    );
    Ok(result.as_u128())
}

const PRICE_TAG: [u8; 8] = [89, 128, 118, 221, 6, 72, 180, 146];
const MAPPING_TAG: [u8; 8] = [40, 244, 110, 80, 255, 214, 243, 188];
