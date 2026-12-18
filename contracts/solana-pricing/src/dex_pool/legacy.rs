use super::*;

// The v1 account omitted these fields. Cargo supplies them from the frozen
// manifest in this crate. All address decoding happens at compile time.
const fn decimals(text: &str) -> u8 {
    match u8::from_str_radix(text, 10) {
        Ok(value) if value <= 18 => value,
        _ => panic!("invalid frozen DEX decimals"),
    }
}

pub(super) fn legacy_quote() -> QuoteBinding {
    QuoteBinding {
        mint: const { Pubkey::from_str_const(env!("DEX_V1_QUOTE")) },
        decimals: const { decimals(env!("DEX_V1_QUOTE_DECIMALS")) },
        rates: [
            const { Pubkey::from_str_const(env!("DEX_V1_RATE_0")) },
            const { Pubkey::from_str_const(env!("DEX_V1_RATE_1")) },
        ],
    }
}

pub(super) fn legacy_route(kind: u8) -> Result<(Pubkey, Pubkey, u8)> {
    macro_rules! route {
        ($prefix:literal) => {
            const {
                (
                    Pubkey::from_str_const(env!(concat!($prefix, "_POOL"))),
                    Pubkey::from_str_const(env!(concat!($prefix, "_BASE"))),
                    decimals(env!(concat!($prefix, "_DECIMALS"))),
                )
            }
        };
    }
    match kind {
        DLMM => Ok(route!("DEX_V1_12")),
        AMM_V4_DOVES => Ok(route!("DEX_V1_13")),
        DLMM_DOVES => Ok(route!("DEX_V1_14")),
        _ => err!(PricingError::Layout),
    }
}
