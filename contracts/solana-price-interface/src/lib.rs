#![no_std]

/// Borsh-compatible return data from read_mark_v1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub market: [u8; 32],
    pub price18: u128,
    pub observed_at: i64,
}

impl Mark {
    pub fn encode(self) -> [u8; 56] {
        let mut bytes = [0; 56];
        bytes[..32].copy_from_slice(&self.market);
        bytes[32..48].copy_from_slice(&self.price18.to_le_bytes());
        bytes[48..].copy_from_slice(&self.observed_at.to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8], market: [u8; 32], now: i64) -> Option<Self> {
        let bytes: &[u8; 56] = bytes.try_into().ok()?;
        let price18 = u128::from_le_bytes(bytes[32..48].try_into().ok()?);
        let observed_at = i64::from_le_bytes(bytes[48..].try_into().ok()?);
        if bytes[..32] != market
            || !(1..(1u128 << 96)).contains(&price18)
            || observed_at <= 0
            || observed_at > now
        {
            return None;
        }
        Some(Self {
            market,
            price18,
            observed_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_the_market_price_time_and_exact_return_layout() {
        let market = [7; 32];
        let mut wire = [0u8; 56];
        wire[..32].copy_from_slice(&market);
        wire[32..48].copy_from_slice(&((1u128 << 96) - 1).to_le_bytes());
        wire[48..].copy_from_slice(&11i64.to_le_bytes());
        let expected = Mark {
            market,
            price18: (1u128 << 96) - 1,
            observed_at: 11,
        };
        assert_eq!(wire, expected.encode());
        assert_eq!(Mark::decode(&wire, market, 11), Some(expected));
        assert_eq!(Mark::decode(&wire, [8; 32], 11), None);
        assert_eq!(Mark::decode(&wire, market, 10), None);
        assert_eq!(Mark::decode(&wire[..55], market, 11), None);
        for invalid in [0u128, 1 << 96] {
            wire[32..48].copy_from_slice(&invalid.to_le_bytes());
            assert_eq!(Mark::decode(&wire, market, 11), None);
        }
    }
}

/// The trading program prepends four fixed accounts to the price program's list.
/// Both calls share Solana's 1024-byte return-data limit.
pub const MAX_MARK_FEEDS: usize = (1024 - 32 - 8 - 4) / 32 - 4;

pub fn valid_mark_account_count(count: usize) -> bool {
    count <= MAX_MARK_FEEDS
}

#[test]
fn account_discovery_fits_both_return_messages() {
    assert!(valid_mark_account_count(0));
    assert!(valid_mark_account_count(MAX_MARK_FEEDS));
    assert!(!valid_mark_account_count(MAX_MARK_FEEDS + 1));
}

extern crate alloc;
use alloc::vec::Vec;

/// V1 wire encoding: market, revision, then a Borsh vector of read-only addresses.
pub struct MarkPriceAccounts {
    pub market: [u8; 32],
    pub revision: u64,
    pub addresses: Vec<[u8; 32]>,
}

impl MarkPriceAccounts {
    pub fn encode(&self) -> Option<Vec<u8>> {
        let len = self.addresses.len();
        if len > MAX_MARK_FEEDS + 4 {
            return None;
        }
        let mut bytes = Vec::with_capacity(44 + 32 * len);
        bytes.extend_from_slice(&self.market);
        bytes.extend_from_slice(&self.revision.to_le_bytes());
        bytes.extend_from_slice(&(len as u32).to_le_bytes());
        for key in &self.addresses {
            bytes.extend_from_slice(key);
        }
        Some(bytes)
    }

    pub fn decode_feeds(bytes: &[u8], expected_market: [u8; 32]) -> Option<Self> {
        let market = bytes.get(..32)?.try_into().ok()?;
        let revision = u64::from_le_bytes(bytes.get(32..40)?.try_into().ok()?);
        let count = u32::from_le_bytes(bytes.get(40..44)?.try_into().ok()?) as usize;
        if market != expected_market
            || !valid_mark_account_count(count)
            || bytes.len() != 44 + count * 32
        {
            return None;
        }
        let addresses = bytes[44..]
            .chunks_exact(32)
            .map(|entry| entry.try_into().unwrap())
            .collect();
        Some(Self {
            market,
            revision,
            addresses,
        })
    }
}

#[test]
fn discovery_preserves_duplicate_addresses_and_rejects_malformed_returns() {
    let list = MarkPriceAccounts {
        market: [3; 32],
        revision: 7,
        addresses: alloc::vec![[5; 32], [5; 32]],
    };
    let mut bytes = list.encode().unwrap();
    let decoded = MarkPriceAccounts::decode_feeds(&bytes, list.market).unwrap();
    assert_eq!(decoded.addresses, list.addresses);
    assert_eq!(decoded.revision, 7);
    assert!(MarkPriceAccounts::decode_feeds(&bytes, [4; 32]).is_none());
    bytes.push(1);
    assert!(MarkPriceAccounts::decode_feeds(&bytes, list.market).is_none());
}
