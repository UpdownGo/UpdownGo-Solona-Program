use super::*;

pub const KIND: u8 = 9;
pub(super) const OWNER: Pubkey = pubkey!("DoVEsk76QybCEHQGzkvYPWLQu9gzNoZZZt3TPiL597e");
pub(super) const TAG: [u8; 8] = [112, 249, 139, 217, 215, 208, 249, 54];

// The retained Scope binding occupies the original Source prefix.
#[derive(AnchorSerialize, AnchorDeserialize, InitSpace)]
pub struct Binding {
    pub feeds: [Pubkey; 2],
    pub mints: [Pubkey; 2],
    pub max_age: u32,
}

impl Binding {
    pub const OFFSET: usize = ScopeBinding::OFFSET + ScopeBinding::INIT_SPACE;
    pub fn load(info: &AccountInfo) -> Result<Self> {
        let data = info.try_borrow_data()?;
        Self::try_from_slice(data.get(Self::OFFSET..).ok_or(PricingError::Layout)?)
            .map_err(|_| error!(PricingError::Layout))
    }

    pub fn read(&self, feeds: &[AccountInfo], now: i64) -> Result<(u128, i64)> {
        require!(feeds.len() == 2, PricingError::Layout);

        let sample = |i: usize| -> Result<(u128, i64)> {
            let (address, mint) = (self.feeds[i], self.mints[i]);
            let info = &feeds[i];
            require_keys_eq!(info.key(), address, PricingError::Mark);
            require_keys_eq!(*info.owner, OWNER, PricingError::Mark);
            let data = info.try_borrow_data()?;
            require!(
                data.len() == 394
                    && data[..8] == TAG
                    && data[8..40] == mint.to_bytes()
                    && data[176] == (-8i8) as u8,
                PricingError::Layout
            );
            let value = u64::from_le_bytes(data[168..176].try_into().unwrap());
            let time = i64::from_le_bytes(data[177..185].try_into().unwrap());
            require!(
                value > 0 && time > 0 && time <= now && now - time <= i64::from(self.max_age),
                PricingError::Mark
            );
            Ok((u128::from(value), time))
        };
        let (n, nt) = sample(0)?;
        let (d, dt) = sample(1)?;
        let price = n * 1_000_000_000_000_000_000 / d;
        require!((1..(1u128 << 96)).contains(&price), PricingError::Mark);
        Ok((price, nt.min(dt)))
    }
}

#[event]
pub struct DovesSelectionChanged {
    pub market: Pubkey,
    pub mechanism: u8,
    pub feeds: [Pubkey; 2],
    pub max_age: u32,
    pub revision: u64,
}
