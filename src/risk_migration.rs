//! Deterministic in-place expansion of accounts created before u16 leverage.
use super::*;
use anchor_lang::solana_program::hash::hash;
use anchor_lang::Discriminator;

#[derive(Accounts)]
pub struct MigrateRiskAccount<'info> {
    #[account(mut)]
    pub payer: Signer<'info>,
    /// CHECK: Only program-owned accounts with an exact supported layout are converted.
    #[account(mut, owner = crate::ID)]
    pub target: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

fn convert(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    let disc = bytes.get(..8).ok_or(Fault::Terms)?;
    let layouts: &[(&str, &[u8], &[usize], &[usize])] = &[
        ("Market", Market::DISCRIMINATOR, &[256, 284], &[177]),
        ("Position", Position::DISCRIMINATOR, &[128], &[81, 113]),
        (
            "NetPosition",
            NetPosition::DISCRIMINATOR,
            &[208],
            &[81, 113],
        ),
    ];
    for &(name, new_disc, sizes, insertions) in layouts {
        if disc == new_disc {
            require!(
                sizes
                    .iter()
                    .any(|size| size + insertions.len() == bytes.len()),
                Fault::Terms
            );
            return Ok(None);
        }
        if disc != &hash(format!("account:{name}").as_bytes()).to_bytes()[..8] {
            continue;
        }
        require!(sizes.contains(&bytes.len()), Fault::Terms);
        let mut out = bytes.to_vec();
        for &offset in insertions.iter().rev() {
            out.insert(offset, 0);
        }
        out[..8].copy_from_slice(new_disc);
        match name {
            "Market" => {
                let market = Market::try_deserialize(&mut out.as_slice())?;
                require!(market.terms.valid(), Fault::Terms);
                ItemSplits::read(&out, MARKET_BASE)?;
            }
            "Position" => {
                Position::try_deserialize(&mut out.as_slice())?;
            }
            _ => {
                NetPosition::try_deserialize(&mut out.as_slice())?;
            }
        }
        return Ok(Some(out));
    }
    err!(Fault::Terms)
}

pub fn migrate(ctx: Context<MigrateRiskAccount>) -> Result<()> {
    let target = ctx.accounts.target.to_account_info();
    let Some(bytes) = convert(&target.try_borrow_data()?)? else {
        return Ok(());
    };
    let rent = Rent::get()?
        .minimum_balance(bytes.len())
        .saturating_sub(target.lamports());
    if rent > 0 {
        anchor_lang::system_program::transfer(
            CpiContext::new(
                ctx.accounts.system_program.to_account_info(),
                anchor_lang::system_program::Transfer {
                    from: ctx.accounts.payer.to_account_info(),
                    to: target.clone(),
                },
            ),
            rent,
        )?;
    }
    target.resize(bytes.len())?;
    target.try_borrow_mut_data()?.copy_from_slice(&bytes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legacy(name: &str, len: usize) -> Vec<u8> {
        let mut bytes = vec![0; len];
        bytes[..8].copy_from_slice(&hash(format!("account:{name}").as_bytes()).to_bytes()[..8]);
        bytes
    }

    #[test]
    fn market_migration_preserves_cash_terms_and_fee_extension() {
        for size in [256, 284] {
            let mut bytes = legacy("Market", size);
            bytes[172..174].copy_from_slice(&200u16.to_le_bytes());
            bytes[176] = 10;
            bytes[201..209].copy_from_slice(&73u64.to_le_bytes());
            if size == 284 {
                bytes[256] = 1;
            }
            let converted = convert(&bytes).unwrap().unwrap();
            let market = Market::try_deserialize(&mut converted.as_slice()).unwrap();
            assert_eq!(
                (market.terms.max_lev, market.terms.maintenance, market.vault),
                (10, 200, 73)
            );
            assert_eq!(&converted[257..], &bytes[256..]);
            assert!(convert(&converted).unwrap().is_none());
        }
    }

    #[test]
    fn position_migration_preserves_snapshot_version_and_round() {
        for (name, size) in [("Position", 128), ("NetPosition", 208)] {
            let mut bytes = legacy(name, size);
            bytes[80] = 5;
            bytes[112] = 10;
            bytes[108..110].copy_from_slice(&200u16.to_le_bytes());
            if size == 208 {
                bytes[115..123].copy_from_slice(&69u64.to_le_bytes());
                bytes[195..203].copy_from_slice(&71u64.to_le_bytes());
            }
            let converted = convert(&bytes).unwrap().unwrap();
            let p = if size == 208 {
                let net = NetPosition::try_deserialize(&mut converted.as_slice()).unwrap();
                assert_eq!((net.version, net.round), (69, 71));
                net.position
            } else {
                Position::try_deserialize(&mut converted.as_slice()).unwrap()
            };
            assert_eq!((p.lev, p.terms.max_lev, p.terms.maintenance), (5, 10, 200));
            assert!(convert(&converted).unwrap().is_none());
        }
    }
}
