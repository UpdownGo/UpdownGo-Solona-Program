//! Optional suffix for self-funded orders. Never pass the wallet signer to a hook.
use super::*;
use anchor_lang::solana_program::system_instruction;

impl<'a, 'i> Session<'a, 'i> {
    fn bootstrap(
        &self,
        owner: Pubkey,
    ) -> Option<(&AccountInfo<'i>, &AccountInfo<'i>, &AccountInfo<'i>)> {
        let [.., system, mint, ata] = self.accounts else {
            return None;
        };
        (self.rules.is_some()
            && !self.facts.get().liquidation
            && self.actor.key() == owner
            && self.actor.is_signer
            && self.actor.is_writable
            && self.actor.owner == &System::id()
            && self.actor.data_is_empty()
            && system.key() == System::id()
            && system.executable
            && ata.key() == pubkey!("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL")
            && ata.executable
            && mint.owner == &token::ID
            && Mint::try_deserialize(&mut &mint.try_borrow_data().ok()?[..]).is_ok())
        .then_some((system, mint, ata))
    }

    fn funding(&self, dest: &AccountInfo, size: usize) -> Result<Option<u64>> {
        let rent = Rent::get()?;
        let due = rent.minimum_balance(size).saturating_sub(dest.lamports());
        Ok((due == 0
            || self
                .actor
                .lamports()
                .saturating_sub(rent.minimum_balance(0))
                >= due)
            .then_some(due))
    }

    #[inline(never)]
    pub(super) fn init_stats(
        &self,
        owner: Pubkey,
        program: &AccountInfo<'i>,
        state: &AccountInfo<'i>,
        signer: &AccountInfo<'i>,
        bump: u8,
    ) -> Result<u8> {
        let Some((system, _, _)) = self.bootstrap(owner) else {
            return Ok(reason::MISSING);
        };
        let size = 1 + v2::Stats::default().try_to_vec()?.len();
        let Some(due) = self.funding(state, size)? else {
            return Ok(reason::RENT);
        };
        if due > 0 {
            invoke(
                &system_instruction::transfer(self.actor.key, state.key, due),
                &[self.actor.clone(), state.clone(), system.clone()],
            )?;
        }
        // The existing InitStats only needs its payer to sign when fully funded.
        invoke_signed(
            &Instruction {
                program_id: program.key(),
                accounts: vec![
                    AccountMeta::new(state.key(), false),
                    AccountMeta::new_readonly(signer.key(), true),
                    AccountMeta::new_readonly(system.key(), false),
                ],
                data: Command::InitStats(crate::ID, self.market.key(), owner).try_to_vec()?,
            },
            &[
                state.clone(),
                signer.clone(),
                system.clone(),
                program.clone(),
            ],
            &[&[
                b"reward-state",
                self.market.key.as_ref(),
                program.key.as_ref(),
                &[bump],
            ]],
        )?;
        Ok(reason::PAID)
    }

    #[inline(never)]
    pub(super) fn init_reward_ata(&self, owner: Pubkey, asset: Pubkey) -> Result<u8> {
        let Some((system, mint, ata)) = self.bootstrap(owner) else {
            return Ok(reason::PAID);
        };
        if mint.key() != asset {
            return Ok(reason::INVALID);
        }
        let key = Pubkey::find_program_address(
            &[owner.as_ref(), token::ID.as_ref(), asset.as_ref()],
            ata.key,
        )
        .0;
        let Some(dest) = self.get(key) else {
            return Ok(reason::MISSING);
        };
        if !dest.is_writable {
            return Ok(reason::INVALID);
        }
        if dest.owner == &token::ID {
            return Ok(match wallet(&dest) {
                Ok(w) if w.owner == owner && w.mint == asset => {
                    if w.is_frozen() {
                        reason::FROZEN
                    } else {
                        reason::PAID
                    }
                }
                _ => reason::INVALID,
            });
        }
        if dest.owner != &System::id() || !dest.data_is_empty() || dest.executable {
            return Ok(reason::INVALID);
        }
        if self.funding(&dest, TokenAccount::LEN)?.is_none() {
            return Ok(reason::RENT);
        }
        invoke(
            &Instruction {
                program_id: ata.key(),
                accounts: vec![
                    AccountMeta::new(owner, true),
                    AccountMeta::new(key, false),
                    AccountMeta::new_readonly(owner, false),
                    AccountMeta::new_readonly(asset, false),
                    AccountMeta::new_readonly(system.key(), false),
                    AccountMeta::new_readonly(token::ID, false),
                ],
                data: vec![1], // Associated Token Account CreateIdempotent
            },
            &[
                self.actor.clone(),
                dest,
                mint.clone(),
                system.clone(),
                self.token.clone(),
                ata.clone(),
            ],
        )?;
        Ok(reason::PAID)
    }
}
