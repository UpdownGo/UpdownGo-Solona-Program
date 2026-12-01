use super::*;

pub fn resolve_preference(max: u16, market: u16, user: u16) -> u16 {
    if user != 0 {
        user
    } else {
        (if market == 0 { 2 } else { market }).min(max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallet_override_precedes_market_default() {
        assert_eq!(resolve_preference(10, 6, 0), 6);
        assert_eq!(resolve_preference(10, 6, 4), 4);
        assert_eq!(resolve_preference(3, 6, 0), 3);
        assert_eq!(resolve_preference(3, 6, 4), 4);
        assert_eq!(resolve_preference(1, 0, 0), 1);
    }
}

#[account]
#[derive(InitSpace)]
pub struct MarketLeverageDefault {
    pub leverage: u16,
}

#[account]
#[derive(InitSpace)]
pub struct UserLeveragePreference {
    pub leverage: u16,
    pub revision: u64,
}

#[derive(Accounts)]
pub struct SetLeverageDefault<'info> {
    #[account(mut, constraint = signer.key() == registry.governor || signer.key() == registry.risk @ Fault::Denied)]
    pub signer: Signer<'info>,
    pub registry: Account<'info, Registry>,
    pub market: Account<'info, Market>,
    #[account(seeds=[b"membership", market.key().as_ref()], bump, has_one=registry, has_one=market)]
    pub membership: Account<'info, Membership>,
    #[account(init_if_needed, payer=signer, space=8+MarketLeverageDefault::INIT_SPACE, seeds=[b"leverage-default",market.key().as_ref()], bump)]
    pub config: Account<'info, MarketLeverageDefault>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct SetLeveragePreference<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,
    pub market: Account<'info, Market>,
    #[account(init_if_needed, payer=owner, space=8+UserLeveragePreference::INIT_SPACE, seeds=[b"leverage-preference",market.key().as_ref(),owner.key().as_ref()], bump)]
    pub preference: Account<'info, UserLeveragePreference>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct ReadLeveragePreference<'info> {
    pub market: Account<'info, Market>,
    /// CHECK: Only the public key is used to derive the preference.
    pub owner: UncheckedAccount<'info>,
    /// CHECK: Canonical PDA; the reader checks ownership and discriminator if initialized.
    #[account(seeds=[b"leverage-default",market.key().as_ref()], bump)]
    pub config: UncheckedAccount<'info>,
    /// CHECK: Canonical PDA; the reader checks ownership and discriminator if initialized.
    #[account(seeds=[b"leverage-preference",market.key().as_ref(),owner.key().as_ref()], bump)]
    pub preference: UncheckedAccount<'info>,
}

pub fn read_optional<T: AccountDeserialize>(info: &AccountInfo) -> Result<Option<T>> {
    if info.owner == &anchor_lang::system_program::ID && info.data_is_empty() {
        return Ok(None);
    }
    require_keys_eq!(*info.owner, crate::ID, Fault::Denied);
    Ok(Some(T::try_deserialize(&mut &info.try_borrow_data()?[..])?))
}

#[event]
pub struct MarketLeverageDefaultSetV1 {
    pub market: Pubkey,
    pub leverage: u16,
}

#[event]
pub struct UserLeveragePreferenceSetV1 {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub leverage: u16,
    pub revision: u64,
}
