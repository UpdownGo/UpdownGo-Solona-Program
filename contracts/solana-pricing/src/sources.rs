use super::*;
use atomic_trade::FeedBinding;
use atomic_trade::{prices::devnet_chainlink_sample, PricePolicy, PumpWindow, WSOL};

// Owner used by deployed v1 policies whose third account slot is empty.
const LEGACY_STORE: Pubkey = pubkey!("HEvSKofvBgfaexv23kMabbYqxasxU3mQ4ibBMEmJWHny");

#[account]
#[derive(InitSpace)]
pub struct Source {
    pub market: Pubkey,
    pub base: Pubkey,
    pub kind: u8,
    pub decimals: u8,
    pub max_age: u32,
    pub accounts: [Pubkey; 3],
}

impl Source {
    pub fn import(&mut self, market: &AccountInfo, legacy: &AccountInfo) -> Result<()> {
        require_keys_eq!(*legacy.owner, MAIN_PROGRAM, PricingError::Authority);
        let m = market.try_borrow_data()?;
        self.market = market.key();
        self.base = Pubkey::new_from_array(m[40..72].try_into().unwrap());
        require!(m[227] == 1, PricingError::Layout);
        let pump = m[228] == 1;
        let seed = if pump {
            b"pump".as_slice()
        } else {
            b"prices".as_slice()
        };
        let expected = Pubkey::find_program_address(&[seed, market.key.as_ref()], &MAIN_PROGRAM).0;
        require_keys_eq!(legacy.key(), expected, PricingError::Authority);
        let raw = legacy.try_borrow_data()?;
        if pump {
            let w = PumpWindow::try_deserialize(&mut &raw[..])?;
            require!(
                w.pool && w.decimals <= 18 && m[72..104] == WSOL.to_bytes(),
                PricingError::Layout
            );
            self.kind = 2;
            self.decimals = w.decimals;
            self.accounts = [w.source, w.base_vault, w.quote_vault];
        } else {
            let p = PricePolicy::try_deserialize(&mut &raw[..])?;
            if MAIN_PROGRAM == pubkey!("7aoTmNjT8irQ5sFwjQQ6LezDjsUFrnCXCt8ynzJVP3zV") {
                crate::scope::feed_accounts(&p)?;
                self.kind = 5;
                self.max_age = p.max_age.min(86400);
                self.accounts = [p.numerator.account, p.numerator.id, p.denominator.id];
                return Ok(());
            }
            require!(
                MAIN_PROGRAM == pubkey!("9xnbrgUywa59i7JFES2nJtrCaU3Za8nZZCxpa38hi1KD")
                    && p.numerator.account != p.denominator.account
                    && p.numerator.id == p.numerator.account
                    && p.denominator.id == p.denominator.account,
                PricingError::Layout
            );
            self.kind = 1;
            self.max_age = p.max_age.min(86400);
            self.accounts = [
                p.numerator.account,
                p.denominator.account,
                Pubkey::default(),
            ];
        }
        Ok(())
    }

    pub fn scope_policy(&self) -> PricePolicy {
        PricePolicy {
            numerator: FeedBinding {
                account: self.accounts[0],
                id: self.accounts[1],
            },
            denominator: FeedBinding {
                account: crate::scope::quote_feed(),
                id: self.accounts[2],
            },
            max_age: self.max_age,
            max_conf_bps: 0,
        }
    }

    pub fn read(&self, feeds: &[AccountInfo], now: i64) -> Result<(u128, i64)> {
        if self.kind == 5 {
            return crate::scope::cross_sample(&self.scope_policy(), feeds, now);
        }
        if matches!(self.kind, 2 | 3 | 4 | 6) {
            let (mint, feeds) = if self.kind == 6 {
                let (mint, feeds) = feeds.split_first().ok_or(PricingError::Layout)?;
                (Some(mint), feeds)
            } else {
                (None, feeds)
            };
            let (feeds, minimum) = if matches!(self.kind, 3 | 4) {
                let (guard, rest) = feeds.split_first().ok_or(PricingError::Layout)?;
                let key = Pubkey::find_program_address(
                    &[b"liquidity-floor", self.market.as_ref()],
                    &crate::ID,
                )
                .0;
                require_keys_eq!(guard.key(), key, PricingError::Authority);
                require_keys_eq!(*guard.owner, crate::ID, PricingError::Authority);
                let floor = LiquidityFloor::try_deserialize(&mut &guard.try_borrow_data()?[..])?;
                require_keys_eq!(floor.market, self.market, PricingError::Authority);
                (rest, Some(floor.min_raw_quote))
            } else {
                (feeds, None)
            };
            let w = PumpWindow {
                source: self.accounts[0],
                base_vault: self.accounts[1],
                quote_vault: self.accounts[2],
                decimals: self.decimals,
                pool: true,
                ..Default::default()
            };
            let price = w.spot(self.base, feeds)?;
            if let Some(mint) = mint {
                require_keys_eq!(mint.key(), self.base, PricingError::Authority);
                require_keys_eq!(*mint.owner, *feeds[1].owner, PricingError::Authority);
                let data = mint.try_borrow_data()?;
                require!(
                    data.len() >= 82 && data[45] == 1 && data[44] == self.decimals,
                    PricingError::Layout
                );
                let supply = u64::from_le_bytes(data[36..44].try_into().unwrap());
                require!(
                    supply > 0
                        && u128::from(raw_reserve(&feeds[1])?) * 1_000_000 >= u128::from(supply),
                    PricingError::Mark
                );
            }
            if self.kind == 4 {
                base_reserve_floor(raw_reserve(&feeds[1])?, self.decimals)?;
            }
            if let Some(minimum) = minimum {
                check_floor(raw_reserve(&feeds[2])?, minimum)?;
            }
            return Ok((price, now));
        }
        require!(
            matches!(self.kind, 1 | 7) && feeds.len() == 2,
            PricingError::Layout
        );
        let sample = |i: usize| -> Result<(u128, i64)> {
            require_keys_eq!(feeds[i].key(), self.accounts[i], PricingError::Mark);
            let owner = if self.kind == 1 {
                LEGACY_STORE
            } else {
                self.accounts[2]
            };
            require_keys_eq!(*feeds[i].owner, owner, PricingError::Mark);
            devnet_chainlink_sample(&feeds[i].try_borrow_data()?, now, self.max_age)
        };
        let (n, nt) = sample(0)?;
        let (d, dt) = sample(1)?;
        let price = n
            .checked_mul(1_000_000_000_000_000_000)
            .ok_or(PricingError::Mark)?
            / d;
        require!((1..(1u128 << 96)).contains(&price), PricingError::Mark);
        Ok((price, nt.min(dt)))
    }

    pub fn load(info: &AccountInfo, market: Pubkey) -> Result<Self> {
        require_keys_eq!(*info.owner, crate::ID, PricingError::Authority);
        let expected = Pubkey::find_program_address(&[b"source", market.as_ref()], &crate::ID).0;
        require_keys_eq!(expected, info.key(), PricingError::Authority);
        let source = Self::try_deserialize(&mut &info.try_borrow_data()?[..])?;
        require_keys_eq!(source.market, market, PricingError::Authority);
        Ok(source)
    }
}

#[derive(Accounts)]
pub struct ImportSource<'info> {
    pub governance: PolicyGovernance<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(init, payer = payer, space = POLICY_SIZE,
        seeds = [b"policy", MAIN_PROGRAM.as_ref(), governance.market.key().as_ref()], bump)]
    pub policy: Account<'info, Policy>,
    #[account(init, payer = payer, space = 8 + Source::INIT_SPACE,
        seeds = [b"source", governance.market.key().as_ref()], bump)]
    pub source: Account<'info, Source>,
    /// CHECK: Validated against the canonical market-specific legacy strategy PDA.
    pub legacy: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[account]
#[derive(InitSpace)]
pub struct LiquidityFloor {
    pub market: Pubkey,
    pub min_raw_quote: u64,
}

#[derive(Accounts)]
pub struct SetSupplyGuard<'info> {
    pub governance: PolicyGovernance<'info>,
    #[account(mut, seeds = [b"policy", MAIN_PROGRAM.as_ref(), governance.market.key().as_ref()], bump,
        constraint = policy.market == governance.market.key() && policy.publisher == Pubkey::default() @ PricingError::Authority)]
    pub policy: Account<'info, Policy>,
    #[account(mut, seeds = [b"source", governance.market.key().as_ref()], bump,
        constraint = source.market == governance.market.key() @ PricingError::Authority)]
    pub source: Account<'info, Source>,
}

#[derive(Accounts)]
pub struct SetSpotFloor<'info> {
    pub governance: PolicyGovernance<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(mut, seeds = [b"policy", MAIN_PROGRAM.as_ref(), governance.market.key().as_ref()], bump,
        constraint = policy.market == governance.market.key() && policy.publisher == Pubkey::default() @ PricingError::Authority)]
    pub policy: Account<'info, Policy>,
    #[account(mut, seeds = [b"source", governance.market.key().as_ref()], bump,
        constraint = source.market == governance.market.key() @ PricingError::Authority)]
    pub source: Account<'info, Source>,
    #[account(init_if_needed, payer = payer, space = 8 + LiquidityFloor::INIT_SPACE,
        seeds = [b"liquidity-floor", governance.market.key().as_ref()], bump)]
    pub floor: Account<'info, LiquidityFloor>,
    pub system_program: Program<'info, System>,
}

fn check_floor(raw: u64, minimum: u64) -> Result<()> {
    require!(minimum > 0 && raw >= minimum, PricingError::Mark);
    Ok(())
}

#[cfg(test)]
mod floor_tests {
    #[test]
    fn floor_is_inclusive_and_zero_is_an_invalid_active_floor() {
        assert!(super::check_floor(49, 50).is_err());
        assert!(super::check_floor(50, 50).is_ok());
        assert!(super::check_floor(50, 0).is_err());
    }
}

pub fn raw_reserve(vault: &AccountInfo) -> Result<u64> {
    let data = vault.try_borrow_data()?;
    let amount = data.get(64..72).ok_or(PricingError::Layout)?;
    Ok(u64::from_le_bytes(
        amount.try_into().map_err(|_| PricingError::Layout)?,
    ))
}

#[cfg(test)]
#[test]
fn two_sided_spot_requires_one_whole_base_token() {
    assert!(base_reserve_floor(999999, 6).is_err());
    assert!(base_reserve_floor(1000000, 6).is_ok());
    assert!(base_reserve_floor(u64::MAX, 19).is_err());
}

pub fn base_reserve_floor(amount: u64, decimals: u8) -> Result<()> {
    require!(decimals <= 18, PricingError::Layout);
    check_floor(amount, 10u64.pow(u32::from(decimals)))
}

#[account]
#[derive(InitSpace)]
pub struct ChainlinkProvider {
    pub store: Pubkey,
    pub revision: u64,
}

#[event]
pub struct ChainlinkProviderChanged {
    pub registry: Pubkey,
    pub store: Pubkey,
    pub revision: u64,
}

#[event]
pub struct ChainlinkFeedsBound {
    pub market: Pubkey,
    pub numerator: Pubkey,
    pub denominator: Pubkey,
    pub store: Pubkey,
    pub max_age: u32,
    pub revision: u64,
}

#[derive(Accounts)]
pub struct SetChainlinkProvider<'info> {
    #[account(mut)]
    pub governor: Signer<'info>,
    /// CHECK: owner, registry discriminator and governor are verified.
    #[account(owner = MAIN_PROGRAM)]
    pub registry: UncheckedAccount<'info>,
    #[account(init_if_needed, payer=governor, space=8+ChainlinkProvider::INIT_SPACE,
        seeds=[b"chainlink-provider",registry.key().as_ref()], bump)]
    pub provider: Account<'info, ChainlinkProvider>,
    /// CHECK: governance selects the executable program providing transmissions.
    #[account(executable)]
    pub store: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct BindChainlinkFeeds<'info> {
    pub governance: PolicyGovernance<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(seeds=[b"chainlink-provider",governance.registry.key().as_ref()], bump)]
    pub provider: Account<'info, ChainlinkProvider>,
    #[account(init_if_needed,payer=payer,space=POLICY_SIZE,
        seeds=[b"policy",MAIN_PROGRAM.as_ref(),governance.market.key().as_ref()], bump)]
    pub policy: Account<'info, Policy>,
    #[account(init_if_needed,payer=payer,space=source.to_account_info().data_len().max(8+Source::INIT_SPACE),
        seeds=[b"source",governance.market.key().as_ref()], bump)]
    pub source: Account<'info, Source>,
    pub system_program: Program<'info, System>,
}

#[account]
#[derive(InitSpace)]
pub struct ScopeProvider {
    pub store: Pubkey,
    pub revision: u64,
}

#[event]
pub struct ScopeProviderChanged {
    pub registry: Pubkey,
    pub store: Pubkey,
    pub revision: u64,
}

#[event]
pub struct ScopeFeedsBound {
    pub market: Pubkey,
    pub numerator: Pubkey,
    pub legs: [ScopeLeg; 2],
    pub mappings: [Pubkey; 2],
    pub denominator: Pubkey,
    pub store: Pubkey,
    pub max_age: u32,
    pub revision: u64,
}

#[derive(Accounts)]
pub struct SetScopeProvider<'info> {
    #[account(mut)]
    pub governor: Signer<'info>,
    /// CHECK: owner, registry discriminator and governor are verified.
    #[account(owner = MAIN_PROGRAM)]
    pub registry: UncheckedAccount<'info>,
    #[account(init_if_needed, payer=governor, space=8+ScopeProvider::INIT_SPACE,
        seeds=[b"scope-provider",registry.key().as_ref()], bump)]
    pub provider: Account<'info, ScopeProvider>,
    /// CHECK: governance selects the executable program providing Scope prices and mappings.
    #[account(executable)]
    pub store: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct BindScopeFeeds<'info> {
    pub governance: PolicyGovernance<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(seeds=[b"scope-provider",governance.registry.key().as_ref()], bump)]
    pub provider: Account<'info, ScopeProvider>,
    #[account(init_if_needed,payer=payer,space=POLICY_SIZE,
        seeds=[b"policy",MAIN_PROGRAM.as_ref(),governance.market.key().as_ref()], bump)]
    pub policy: Account<'info, Policy>,
    #[account(init_if_needed,payer=payer,space=source.to_account_info().data_len().max(8+Source::INIT_SPACE),
        seeds=[b"source",governance.market.key().as_ref()], bump)]
    pub source: Account<'info, Source>,
    pub system_program: Program<'info, System>,
}
