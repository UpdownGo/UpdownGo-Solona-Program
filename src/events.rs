//! Public Anchor event payloads; preserve the discriminators and layouts of published versions.
use super::*;
#[event(discriminator = [82, 174, 89, 14, 35, 3, 140, 247])]
pub struct MarketCreated {
    pub market: Pubkey,
    pub admin: Pubkey,
    pub base: Pubkey,
    pub quote: Pubkey,
    pub custody: Pubkey,
    pub publisher: Pubkey,
    pub terms: Risk,
}
#[event(discriminator = [71, 205, 188, 194, 15, 71, 219, 244])]
pub struct MarketConfigured {
    pub market: Pubkey,
    pub terms: Risk,
    pub paused: bool,
}
#[event]
pub struct PricePublished {
    pub market: Pubkey,
    pub publisher: Pubkey,
    pub price: u128,
    pub observed_at: i64,
}
#[event]
pub struct PublisherChanged {
    pub market: Pubkey,
    pub publisher: Pubkey,
}
#[event]
pub struct PricePolicyChanged {
    pub market: Pubkey,
    pub numerator: FeedBinding,
    pub denominator: FeedBinding,
    pub max_age: u32,
    pub max_conf_bps: u16,
}
#[event]
pub struct VaultFunded {
    pub market: Pubkey,
    pub funder: Pubkey,
    pub amount: u64,
    pub vault_after: u64,
}
#[event(discriminator = [156, 86, 250, 165, 31, 104, 86, 90])]
pub struct PositionOpened {
    pub market: Pubkey,
    pub position: Pubkey,
    pub owner: Pubkey,
    pub margin: u64,
    pub leverage: u16,
    pub long: bool,
    pub entry: u128,
    pub limit: Option<u128>,
    pub opened: i64,
    pub rules_version: u8,
    pub terms: Risk,
    pub collateral_after: u64,
}
#[event]
pub struct PositionClosed {
    pub market: Pubkey,
    pub position: Pubkey,
    pub owner: Pubkey,
    pub executor: Pubkey,
    pub margin: u64,
    pub mark: u128,
    pub result: Settlement,
    pub collateral_after: u64,
    pub vault_after: u64,
    pub fees_after: u64,
}
#[event]
pub struct FeesReleased {
    pub market: Pubkey,
    pub executor: Pubkey,
    pub recipient: Pubkey,
    pub token_account: Pubkey,
    pub amount: u64,
    pub fees_after: u64,
}
#[event]
pub struct RegistryCreated {
    pub registry: Pubkey,
    pub governor: Pubkey,
    pub treasury: Pubkey,
}
#[event]
pub struct GovernanceProposed {
    pub registry: Pubkey,
    pub nominee: Pubkey,
}
#[event]
pub struct GovernanceAccepted {
    pub registry: Pubkey,
    pub governor: Pubkey,
}
#[event]
pub struct RolesAssigned {
    pub registry: Pubkey,
    pub registrar: Pubkey,
    pub risk: Pubkey,
    pub guardian: Pubkey,
    pub finance: Pubkey,
}
#[event]
pub struct AssetRegistered {
    pub registry: Pubkey,
    pub asset: Pubkey,
    pub id: Pubkey,
}
#[event]
pub struct CollateralChanged {
    pub registry: Pubkey,
    pub mint: Pubkey,
    pub enabled: bool,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy)]
pub struct Balances {
    pub collateral: u64,
    pub vault: u64,
    pub fees: u64,
    pub wallet: u64,
}
impl Balances {
    pub fn read(f: &Funds) -> Self {
        Self {
            collateral: f.market.collateral,
            vault: f.market.vault,
            fees: f.market.fees,
            wallet: f.wallet.amount,
        }
    }
}
#[event]
pub struct PositionChange {
    pub market: Pubkey,
    pub position: Pubkey,
    pub owner: Pubkey,
    pub actor: Pubkey,
    pub wallet: Pubkey,
    pub closing: bool,
    pub long: bool,
    pub entry: u128,
    pub exit_price: u128,
    pub notional_before: u128,
    pub notional_after: u128,
    pub loss: bool,
    pub magnitude: [u64; 4],
    pub before_balances: Balances,
    pub after_balances: Balances,
}

#[event]
pub struct FeesAllocated {
    pub market: Pubkey,
    pub management: bool,
    pub charged: u64,
    pub vault: u64,
    pub stake: u64,
    pub platform: u64,
}
#[event]
pub struct FeeSplitChanged {
    pub registry: Pubkey,
    pub market: Pubkey,
    pub previous: FeeSplit,
    pub current: FeeSplit,
}

#[event]
pub struct ItemFeeSplitChanged {
    pub account: Pubkey,
    pub item: u8,
    pub overridden: bool,
    pub split: FeeSplit,
    pub revision: u64,
}
#[event]
pub struct ItemFeeAllocated {
    pub market: Pubkey,
    pub item: u8,
    pub charged: u64,
    pub split: FeeSplit,
    pub vault: u64,
    pub stake: u64,
    pub platform: u64,
}
#[event]
pub struct LossAllocated {
    pub market: Pubkey,
    pub liquidation: bool,
    pub charged: u64,
    pub vault: u64,
    pub stake: u64,
}
#[event]
pub struct StakeMinted {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub unpaid: [u64; 4],
    pub shares: [u64; 4],
}
#[event]
pub struct StakeRedeemed {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub shares: [u64; 4],
    pub payout: u64,
    pub dust: u64,
}
#[event]
pub struct StakeRevenue {
    pub market: Pubkey,
    pub fees: u64,
    pub loss: u64,
    pub cash: u64,
    pub index: [u64; 4],
    pub shares: [u64; 4],
}
#[event]
pub struct BuilderPaid {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub recipient: Pubkey,
    pub amount: u64,
}

#[event]
pub struct TreasuryChanged {
    pub registry: Pubkey,
    pub previous: Pubkey,
    pub current: Pubkey,
    pub actor: Pubkey,
}

#[event]
pub struct RoleChanged {
    pub registry: Pubkey,
    pub role: u8,
    pub previous: Pubkey,
    pub current: Pubkey,
    pub actor: Pubkey,
}
