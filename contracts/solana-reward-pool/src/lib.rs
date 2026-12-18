#![allow(unexpected_cfgs)]
use anchor_lang::prelude::*;
use anchor_lang::solana_program::entrypoint::ProgramResult;
use atomic_hook_interface::*;
anchor_lang::solana_program::entrypoint!(process);
use anchor_spl::token;
pub fn process(id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let cmd = Command::try_from_slice(data).map_err(|_| BAD)?;
    let state = accounts.first().ok_or(BAD)?;
    match cmd {
        Command::Init(p) => {
            check(
                p.assets.is_empty()
                    && state.owner == id
                    && state.is_signer
                    && state.try_borrow_data()?.first() == Some(&0)
                    && p.total == 0,
            )?;
            write(state, 2, &p)
        }
        Command::Pay(..) | Command::Fund(..) => pool_action(id, accounts, cmd),
        _ => Err(BAD),
    }
}
fn pool_action(id: &Pubkey, accounts: &[AccountInfo], cmd: Command) -> ProgramResult {
    let [state, actor, rest @ ..] = accounts else {
        return Err(BAD);
    };
    check(state.owner == id && actor.is_signer)?;
    let p: Pool = read(state, 2)?;
    let (authority, bump) = Pubkey::find_program_address(&[b"vault", state.key.as_ref()], id);
    let [vault, user, signer, program, ..] = rest else {
        return Err(BAD);
    };
    check(signer.key() == authority && program.key() == token::ID && vault.key() != user.key())?;
    let v = wallet(vault)?;
    let w = wallet(user)?;
    check(v.owner == authority && w.mint == v.mint)?;
    let (inbound, amount) = match cmd {
        Command::Pay(n, owner) => {
            check(
                actor.key() == p.core_authority
                    && p.assets.is_empty()
                    && vault.key() == p.principal
                    && owner == w.owner,
            )?;
            if v.amount < n {
                msg!("RewardSkipped insufficient {}", n);
                return Ok(());
            }
            (false, n)
        }
        Command::Fund(n) => {
            check(
                p.assets.is_empty()
                    && actor.key() == p.manager
                    && w.owner == p.manager
                    && vault.key() == p.principal,
            )?;
            (true, n)
        }
        _ => return Err(BAD),
    };
    transfer(state, actor, rest, bump, inbound, amount)?;
    Ok(())
}
