// Versioned tails preserve the original Market (256) and DefaultFeeSplit (14) layouts.
use super::*;
pub const MARKET_BASE: usize = 257;
pub const DEFAULT_BASE: usize = 14;
pub const ITEM_BYTES: usize = 28;
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Default)]
pub struct ItemSplits {
    pub version: u8,
    pub mask: u8,
    pub splits: [FeeSplit; 3],
    pub revision: u64,
}
impl ItemSplits {
    pub fn read(data: &[u8], offset: usize) -> Result<Self> {
        if data.len() == offset { return Ok(Self::default()); }
        require!(data.len() >= offset + ITEM_BYTES, Fault::Terms);
        let value = Self::deserialize(&mut &data[offset..])?;
        require!(value.version == 1 && value.mask <= 7, Fault::Terms);
        Ok(value)
    }
    pub fn select(&self, item: usize) -> Option<FeeSplit> {
        if self.mask & (1 << item) != 0 { Some(self.splits[item]) } else { None }
    }
    fn update(&mut self, item: u8, split: Option<FeeSplit>) -> Result<()> {
        require!(item < 3, Fault::Terms);
        if let Some(value) = split {
            value.validate()?;
            self.splits[item as usize] = value;
            self.mask |= 1 << item;
        } else { self.mask &= !(1 << item); }
        self.version = 1;
        self.revision = self.revision.checked_add(1).ok_or(Fault::Terms)?;
        Ok(())
    }
}
#[derive(Accounts)]
pub struct ConfigurePoolItem<'info> {
    #[account(mut)]
    pub signer: Signer<'info>,
    pub registry: Account<'info, Registry>,
    #[account(mut)]
    pub market: Account<'info, Market>,
    #[account(has_one=registry,has_one=market)]
    pub membership: Account<'info, Membership>,
    pub system_program: Program<'info, System>,
}
pub fn write_item<'info>(account: &AccountInfo<'info>, payer: &Signer<'info>, system: &Program<'info, System>, offset: usize, mut value: ItemSplits, item: u8, split: Option<FeeSplit>) -> Result<()> {
    value.update(item, split)?;
    let size = offset + ITEM_BYTES;
    if account.data_len() < size {
        let rent = Rent::get()?.minimum_balance(size).saturating_sub(account.lamports());
        if rent > 0 {
            anchor_lang::system_program::transfer(CpiContext::new(system.to_account_info(),
                anchor_lang::system_program::Transfer { from: payer.to_account_info(), to: account.clone() }), rent)?;
        }
        account.resize(size)?;
    }
    value.serialize(&mut &mut account.try_borrow_mut_data()?[offset..])?;
    emit!(ItemFeeSplitChanged { account: account.key(), item, overridden: split.is_some(), split: split.unwrap_or_default(), revision: value.revision });
    Ok(())
}
pub fn needs_global(m: &Account<Market>) -> bool {
    m.managed && (!m.split_override || m.to_account_info().data_len() > MARKET_BASE)
}
pub fn resolve<'a, 'i>(m: &Account<Market>, accounts: &'a [AccountInfo<'i>]) -> Result<([FeeSplit; 3], &'a [AccountInfo<'i>])> {
    let initial = FeeSplit { vault: 0, stake: 0, platform: 10000 };
    let local = ItemSplits::read(&m.to_account_info().try_borrow_data()?, MARKET_BASE)?;
    let mut global = initial;
    let mut items = ItemSplits::default();
    let mut rest = accounts;
    if needs_global(m) {
        let [member, config, remaining @ ..] = accounts else { return err!(Fault::Terms); };
        let pda = |seeds: &[&[u8]]| Pubkey::find_program_address(seeds, &crate::ID).0;
        require!(member.key() == pda(&[b"membership", m.key().as_ref()]) && member.owner == &crate::ID, Fault::Denied);
        let membership = Membership::try_deserialize(&mut &member.try_borrow_data()?[..])?;
        require!(config.key() == pda(&[b"fee_split", membership.registry.as_ref()]), Fault::Denied);
        if !config.data_is_empty() {
            require!(config.owner == &crate::ID, Fault::Denied);
            let data = config.try_borrow_data()?;
            global = DefaultFeeSplit::try_deserialize(&mut &data[..])?.split;
            items = ItemSplits::read(&data, DEFAULT_BASE)?;
        }
        rest = remaining;
    }
    Ok((std::array::from_fn(|i| local.select(i).unwrap_or_else(|| {
        if m.split_override && m.to_account_info().data_len() == MARKET_BASE { m.fee_split }
        else { items.select(i).unwrap_or(global) }
    })), rest))
}
pub fn reset_items(account: &AccountInfo, offset: usize) -> Result<()> {
    if account.data_len() > offset {
        let mut value = ItemSplits::read(&account.try_borrow_data()?, offset)?;
        value.mask = 0;
        value.revision = value.revision.checked_add(1).ok_or(Fault::Terms)?;
        value.serialize(&mut &mut account.try_borrow_mut_data()?[offset..])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_tails_and_item_updates_are_compatible() {
        for base in [MARKET_BASE, DEFAULT_BASE] {
            let original = vec![7u8; base];
            let mut items = ItemSplits::read(&original, base).unwrap();
            assert_eq!(items.mask, 0);
            items.update(0, Some(FeeSplit {vault: 1000, stake: 2000, platform: 7000})).unwrap();
            items.update(2, Some(FeeSplit {vault: 0, stake: 0, platform: 10000})).unwrap();
            let mut bytes = original.clone();
            items.serialize(&mut bytes).unwrap();
            assert_eq!(&bytes[..base], original);
            assert_eq!(bytes.len(), base + ITEM_BYTES);
            let mut restored = ItemSplits::read(&bytes, base).unwrap();
            assert_eq!(restored.select(0).unwrap().stake, 2000);
            assert!(restored.select(1).is_none());
            restored.update(0, None).unwrap();
            assert!(restored.select(0).is_none());
            assert_eq!(restored.select(2).unwrap().platform, 10000);
            assert_eq!(restored.revision, 3);
            assert!(restored.update(3, None).is_err());
            assert!(restored.update(1, Some(FeeSplit::default())).is_err());
            bytes[base] = 2;
            assert!(ItemSplits::read(&bytes, base).is_err());
        }
    }
}
