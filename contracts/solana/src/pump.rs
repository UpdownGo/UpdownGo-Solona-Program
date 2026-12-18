use super::*;
use anchor_spl::token_interface;

pub const PUMP: Pubkey = pubkey!("6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P");
pub const SWAP: Pubkey = pubkey!("pAMMBay6oceH9fJKBRHGP5D4bD4sWpmSwMn52FMfXEA");
pub const WSOL: Pubkey = pubkey!("So11111111111111111111111111111111111111112");

#[account]
#[derive(Default)]
pub struct PumpWindow {
    pub source: Pubkey,
    pub base_vault: Pubkey,
    pub quote_vault: Pubkey,
    pub decimals: u8,
    pub pool: bool,
    // Reserved historical fields: preserve the deployed account encoding.
    // Spot pricing never reads or updates these fields.
    pub start: i64,
    pub last: i64,
    pub published: i64,
    pub previous: u128,
    pub weighted: u128,
    pub average: u128,
}
#[derive(Accounts)]
pub struct BindPump<'info> {
    pub control: Control<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(address = control.market.base)]
    pub mint: InterfaceAccount<'info, token_interface::Mint>,
    #[account(init_if_needed,payer=payer,space=8+96+2+24+48,seeds=[b"pump",control.market.key().as_ref()],bump)]
    pub window: Account<'info, PumpWindow>,
    pub system_program: Program<'info, System>,
}
#[derive(Accounts)]
pub struct SamplePump<'info> {
    pub market: Account<'info, Market>,
    #[account(mut,seeds=[b"pump",market.key().as_ref()],bump)]
    pub window: Account<'info, PumpWindow>,
}
fn slice<const N: usize>(d: &[u8], offset: usize) -> Result<[u8; N]> {
    d.get(offset..offset + N)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| error!(Fault::Price))
}
pub fn curve(base: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"bonding-curve", base.as_ref()], &PUMP).0
}
pub fn pool_address(base: &Pubkey) -> Pubkey {
    let creator = Pubkey::find_program_address(&[b"pool-authority", base.as_ref()], &PUMP).0;
    Pubkey::find_program_address(
        &[
            b"pool",
            &[0, 0],
            creator.as_ref(),
            base.as_ref(),
            WSOL.as_ref(),
        ],
        &SWAP,
    )
    .0
}
impl PumpWindow {
    pub fn bind(
        &mut self,
        base: Pubkey,
        decimals: u8,
        pool: bool,
        accounts: &[AccountInfo],
    ) -> Result<()> {
        require!(pool && decimals <= 18, Fault::Price);
        let source = accounts.first().ok_or(Fault::Price)?.key();
        *self = Self {
            source,
            decimals,
            pool,
            ..Self::default()
        };
        {
            let data = accounts.first().ok_or(Fault::Price)?.try_borrow_data()?;
            self.base_vault = Pubkey::new_from_array(slice(&data, 139)?);
            self.quote_vault = Pubkey::new_from_array(slice(&data, 171)?);
        }
        self.spot(base, accounts)?;
        Ok(())
    }
    pub fn spot(&self, base: Pubkey, accounts: &[AccountInfo]) -> Result<u128> {
        require!(self.pool, Fault::Price);
        let src = accounts.first().ok_or(Fault::Price)?;
        require_keys_eq!(src.key(), self.source, Fault::Price);
        let d = src.try_borrow_data()?;
        let (tokens, quote) = {
            require_keys_eq!(*src.owner, SWAP, Fault::Price);
            require!(
                accounts.len() == 3
                    && slice::<8>(&d, 0)? == [241, 154, 109, 4, 17, 177, 109, 188]
                    && slice::<32>(&d, 43)? == base.to_bytes()
                    && slice::<32>(&d, 75)? == WSOL.to_bytes(),
                Fault::Price
            );
            let balance = |acc: &AccountInfo, address: Pubkey, mint: Pubkey| -> Result<u64> {
                require_keys_eq!(acc.key(), address, Fault::Price);
                require!(
                    *acc.owner == token::ID || *acc.owner == anchor_spl::token_2022::ID,
                    Fault::Price
                );
                let data = acc.try_borrow_data()?;
                require!(
                    slice::<32>(&data, 0)? == mint.to_bytes()
                        && slice::<32>(&data, 32)? == self.source.to_bytes(),
                    Fault::Price
                );
                Ok(u64::from_le_bytes(slice(&data, 64)?))
            };
            let raw = balance(&accounts[2], self.quote_vault, WSOL)?;
            // Older canonical pools predate the appended signed quote reserve.
            let adjustment = if d.len() <= 245 {
                0
            } else {
                i128::from_le_bytes(slice(&d, 245)?)
            };
            let effective = adjustment
                .checked_add(i128::from(raw))
                .ok_or(Fault::Price)?;
            (
                balance(&accounts[1], self.base_vault, base)?,
                u128::try_from(effective).map_err(|_| Fault::Price)?,
            )
        };
        require!(tokens > 0 && quote > 0, Fault::Price);
        let value = math::Wide::from(quote)
            * math::Wide::from(10u128.pow(9 + u32::from(self.decimals)))
            / math::Wide::from(tokens);
        require!(
            !value.is_zero() && value < math::Wide::from(1u128 << 96),
            Fault::Price
        );
        Ok(value.as_u128())
    }
    pub fn execution_price(
        &self,
        base: Pubkey,
        accounts: &[AccountInfo],
        _now: i64,
    ) -> Result<u128> {
        self.spot(base, accounts)
    }

}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(key: Pubkey, owner: Pubkey, data: Vec<u8>) -> AccountInfo<'static> {
        AccountInfo::new(
            Box::leak(Box::new(key)),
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
    fn retired_curve_binding_is_rejected_without_mutation() {
        let base = Pubkey::new_unique();
        let mut data = vec![0; 115];
        data[..8].copy_from_slice(&[23, 183, 248, 55, 96, 216, 172, 96]);
        data[8..16].copy_from_slice(&1_000_000u64.to_le_bytes());
        data[16..24].copy_from_slice(&2_000_000_000u64.to_le_bytes());
        let mut window = PumpWindow::default();
        let before = window.try_to_vec().unwrap();
        assert!(window.bind(base, 6, false, &[fixture(curve(&base), PUMP, data)]).is_err());
        assert_eq!(window.try_to_vec().unwrap(), before);
    }

    #[test]
    fn existing_spot_market_preserves_old_position_settlement() {
        let base = Pubkey::new_unique();
        let mut d = vec![0; 115];
        d[..8].copy_from_slice(&[23, 183, 248, 55, 96, 216, 172, 96]);
        d[8..16].copy_from_slice(&1_000_000u64.to_le_bytes());
        d[16..24].copy_from_slice(&2_000_000_000u64.to_le_bytes());
        let mut w = PumpWindow::default();
        assert!(w
            .bind(base, 6, false, &[fixture(curve(&base), SWAP, d.clone())])
            .is_err());
        assert!(w
            .bind(
                Pubkey::new_unique(),
                6,
                false,
                &[fixture(curve(&base), PUMP, d.clone())]
            )
            .is_err());
        let old_position = Position {
            market: Pubkey::new_unique(),
            owner: Pubkey::new_unique(),
            margin: 100_000,
            lev: 1,
            long: true,
            opened: 121,
            entry: 2_000_000_000_000_000_000,
            terms: Risk::default(),
            rules_version: 1, indexed: false,
        };
        let pool = Pubkey::new_unique();
        let vault = |mint: Pubkey, amount: u64| {
            let mut data = vec![0; 165];
            data[..32].copy_from_slice(mint.as_ref());
            data[32..64].copy_from_slice(pool.as_ref());
            data[64..72].copy_from_slice(&amount.to_le_bytes());
            fixture(Pubkey::new_unique(), token::ID, data)
        };
        let a = vault(base, 1_000_000);
        let b = vault(WSOL, 3_000_000_000);
        let mut data = vec![0; 261];
        data[..8].copy_from_slice(&[241, 154, 109, 4, 17, 177, 109, 188]);
        for (offset, key) in [(43, base), (75, WSOL), (139, a.key()), (171, b.key())] {
            data[offset..offset + 32].copy_from_slice(key.as_ref());
        }
        let migrated = [fixture(pool, SWAP, data), a, b];
        w.bind(base, 6, true, &migrated).unwrap();
        assert_eq!(w.source, pool);
        let mark = w.execution_price(base, &migrated, 122).unwrap();
        assert_eq!(mark, 3_000_000_000_000_000_000);
        let exit = math::evaluate(&old_position, mark, 1, 20_000);
        assert_eq!(exit.paid, 20_000);
        assert_eq!(exit.payout, 120_000);
        migrated[0].try_borrow_mut_data().unwrap()[245..261]
            .copy_from_slice(&(-1_000_000_000i128).to_le_bytes());
        assert_eq!(
            w.execution_price(base, &migrated, 10_000).unwrap(),
            2_000_000_000_000_000_000
        );
        migrated[1].try_borrow_mut_data().unwrap()[64..72].fill(0);
        assert!(w.spot(base, &migrated).is_err());
    }
    #[test]
    fn historical_window_layout_decodes_but_curve_execution_is_disabled() {
        // Frozen 178-byte layout: discriminator + 3 keys + flags + 3 i64 + 3 u128.
        let mut bytes = vec![0u8; 178];
        bytes[..8].copy_from_slice(&[186, 73, 0, 123, 121, 85, 223, 253]);
        bytes[104] = 6;
        bytes[106..114].copy_from_slice(&100i64.to_le_bytes());
        bytes[114..122].copy_from_slice(&120i64.to_le_bytes());
        bytes[122..130].copy_from_slice(&120i64.to_le_bytes());
        bytes[162..178].copy_from_slice(&1000u128.to_le_bytes());
        let window = PumpWindow::try_deserialize(&mut bytes.as_slice()).unwrap();
        assert_eq!(window.average, 1000);
        assert_eq!(window.published, 120);
        let mut encoded = Vec::new();
        window.try_serialize(&mut encoded).unwrap();
        assert_eq!(encoded, bytes);
        assert!(window.execution_price(Pubkey::new_unique(), &[], 120).is_err());
    }
}
