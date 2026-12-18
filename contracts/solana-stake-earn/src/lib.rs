#![allow(unexpected_cfgs)]
use anchor_lang::prelude::*;
use anchor_lang::solana_program::entrypoint::ProgramResult;
use atomic_hook_interface::*;
anchor_lang::solana_program::entrypoint!(process);
use anchor_spl::token;
fn credit(p: &mut Pool, i: usize, n: u64) -> R<()> {
    let (index, reserve) = p.next_credit(i, n)?;
    p.assets[i].index = index;
    p.assets[i].reserve = reserve;
    Ok(())
}
fn settle(pool: &Pool, u: &mut Position) -> R<()> {
    for (i, a) in pool.assets.iter().enumerate() {
        let delta = a.index.checked_sub(u.index[i]).ok_or(BAD)?;
        let shares = u128::from(u.shares);
        let n = (delta / UNIT)
            .checked_mul(shares)
            .and_then(|v| v.checked_add((delta % UNIT) * shares / UNIT))
            .ok_or(BAD)?;
        u.owed[i] = u.owed[i]
            .checked_add(n.try_into().map_err(|_| BAD)?)
            .ok_or(BAD)?;
        u.index[i] = a.index;
    }
    Ok(())
}
// Reserved tail of the 512-byte legacy market account. Never overlaps serialized assets.
const RETIRED: &[u8; 8] = b"RETIRED1";
fn retired(state: &AccountInfo, tag: u8) -> R<bool> {
    Ok(tag == 2 && state.data_len() == 512 && state.try_borrow_data()?[504..] == RETIRED[..])
}

fn authorized(pool: &Pool, tag: u8, actor: Pubkey, market: Option<&AccountInfo>) -> bool {
    if tag == 2 {
        return actor == pool.core_authority;
    }
    let Some(market) = market else {
        return false;
    };
    market.owner == &pool.core_authority
        && actor
            == Pubkey::find_program_address(&[b"hooks", market.key.as_ref()], &pool.core_authority)
                .0
}

fn quote_credit(
    id: &Pubkey,
    accounts: &[AccountInfo],
    mint: Pubkey,
    amount: u64,
) -> R<CreditRoute> {
    use atomic_hook_interface::v2::codes::*;
    let skip = |reason: u16| {
        Ok(CreditRoute {
            reason: reason as u8,
            ..Default::default()
        })
    };
    let [state, market, actor] = accounts else {
        return skip(REASON_MISSING);
    };
    let tag = state
        .try_borrow_data()?
        .first()
        .copied()
        .unwrap_or_default();
    if state.owner != id || !matches!(tag, 2 | PLATFORM_EARN) || retired(state, tag)? {
        return skip(REASON_INVALID);
    }
    let Ok(pool) = read::<Pool>(state, tag) else {
        return skip(REASON_INVALID);
    };
    if !authorized(&pool, tag, actor.key(), Some(market)) {
        return skip(REASON_INVALID);
    }
    if pool.total == 0 {
        return skip(REASON_NO_STAKE);
    }
    let Some((i, a)) = pool.assets.iter().enumerate().find(|(_, a)| a.mint == mint) else {
        return skip(REASON_ASSET);
    };
    if !pool.can_credit(i, amount) {
        return skip(REASON_CAPACITY);
    }
    Ok(CreditRoute {
        reason: REASON_PAID as u8,
        destination: a.vault,
        route: i.try_into().map_err(|_| BAD)?,
        minimum_balance: a.reserve,
    })
}

pub fn process(id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let cmd = Command::try_from_slice(data).map_err(|_| BAD)?;
    let state = accounts.first().ok_or(BAD)?;
    let platform = matches!(&cmd, Command::InitPlatform(_));
    match cmd {
        Command::QuoteCredit(mint, n) => {
            let reply = quote_credit(id, accounts, mint, n)?;
            anchor_lang::solana_program::program::set_return_data(
                &reply.try_to_vec().map_err(|_| BAD)?,
            );
            Ok(())
        }
        Command::RetireLegacy => {
            let [state, manager] = accounts else {
                return Err(BAD);
            };
            check(state.owner == id && state.data_len() == 512 && manager.is_signer)?;
            let p: Pool = read(state, 2)?;
            check(
                p.manager == manager.key()
                    && p.total == 0
                    && p.assets.len() <= 4
                    && p.assets.iter().all(|a| a.reserve == 0),
            )?;
            let mut d = state.try_borrow_mut_data()?;
            check(d[504..] == [0; 8])?;
            d[504..].copy_from_slice(RETIRED);
            Ok(())
        }
        Command::Init(p) | Command::InitPlatform(p) => {
            check(!p.assets.is_empty())?;
            check(
                state.owner == id
                    && state.is_signer
                    && state.try_borrow_data()?.first() == Some(&0)
                    && p.total == 0
                    && p.assets.len() <= 8,
            )?;
            for (i, a) in p.assets.iter().enumerate() {
                check(
                    a.reserve == 0
                        && a.index == 0
                        && a.vault != p.principal
                        && !p.assets[..i]
                            .iter()
                            .any(|x| x.mint == a.mint || x.vault == a.vault),
                )?;
            }
            if platform {
                let [_, manager, core, principal, vaults @ ..] = accounts else {
                    return Err(BAD);
                };
                let signer = Pubkey::find_program_address(&[b"vault", state.key.as_ref()], id).0;
                check(
                    manager.is_signer
                        && manager.key() == p.manager
                        && core.executable
                        && core.key() == p.core_authority
                        && principal.key() == p.principal
                        && wallet(principal)?.owner == signer
                        && vaults.len() == p.assets.len(),
                )?;
                for (asset, vault) in p.assets.iter().zip(vaults) {
                    let w = wallet(vault)?;
                    check(asset.vault == vault.key() && w.owner == signer && w.mint == asset.mint)?;
                }
                write(state, PLATFORM_EARN, &p)
            } else {
                write(state, 2, &p)
            }
        }
        Command::Notify(..)
        | Command::Stake(..)
        | Command::Exit(..)
        | Command::Claim(..)
        | Command::TopUp(..) => pool_action(id, accounts, cmd),
        _ => Err(BAD),
    }
}
fn pool_action(id: &Pubkey, accounts: &[AccountInfo], cmd: Command) -> ProgramResult {
    let [state, actor, rest @ ..] = accounts else {
        return Err(BAD);
    };
    check(state.owner == id && actor.is_signer)?;
    let tag = *state.try_borrow_data()?.first().ok_or(BAD)?;
    check(tag == 2 || tag == PLATFORM_EARN)?;
    if matches!(
        cmd,
        Command::Stake(..) | Command::TopUp(..) | Command::Notify(..)
    ) {
        check(!retired(state, tag)?)?;
    }
    let mut p: Pool = read(state, tag)?;
    let (authority, bump) = Pubkey::find_program_address(&[b"vault", state.key.as_ref()], id);
    if let Command::Notify(i, n) = cmd {
        let vault = rest.first().ok_or(BAD)?;
        check(authorized(&p, tag, actor.key(), rest.get(1)))?;
        credit(&mut p, i.into(), n)?;
        let a = &p.assets[i as usize];
        let w = wallet(vault)?;
        check(
            a.vault == vault.key()
                && w.owner == authority
                && w.mint == a.mint
                && w.amount >= a.reserve,
        )?;
        return write(state, tag, &p);
    }
    let [vault, user, signer, program, tail @ ..] = rest else {
        return Err(BAD);
    };
    check(signer.key() == authority && program.key() == token::ID && vault.key() != user.key())?;
    let v = wallet(vault)?;
    let w = wallet(user)?;
    check(v.owner == authority && w.mint == v.mint)?;
    let (inbound, amount) = match cmd {
        Command::TopUp(i, n) => {
            check(actor.key() == p.manager && w.owner == actor.key())?;
            credit(&mut p, i.into(), n)?;
            let asset = &p.assets[i as usize];
            check(asset.vault == vault.key() && asset.mint == v.mint)?;
            (true, n)
        }
        _ => {
            let position = tail.first().ok_or(BAD)?;
            check(!p.assets.is_empty() && position.owner == id && w.owner == actor.key())?;
            let mut u: Position = if position.try_borrow_data()?.first() == Some(&0) {
                check(position.is_signer)?;
                Position {
                    pool: state.key(),
                    owner: actor.key(),
                    ..Position::default()
                }
            } else {
                read(position, 3)?
            };
            check(u.pool == state.key() && u.owner == actor.key())?;
            settle(&p, &mut u)?;
            let transfer = match cmd {
                Command::Stake(n) => {
                    check(vault.key() == p.principal)?;
                    p.total = p.total.checked_add(n).ok_or(BAD)?;
                    u.shares = u.shares.checked_add(n).ok_or(BAD)?;
                    (true, n)
                }
                Command::Exit(n) => {
                    check(vault.key() == p.principal)?;
                    p.total = p.total.checked_sub(n).ok_or(BAD)?;
                    u.shares = u.shares.checked_sub(n).ok_or(BAD)?;
                    (false, n)
                }
                Command::Claim(i) => {
                    let a = p.assets.get_mut(i as usize).ok_or(BAD)?;
                    check(vault.key() == a.vault && a.mint == v.mint)?;
                    let n = std::mem::take(&mut u.owed[i as usize]);
                    a.reserve = a.reserve.checked_sub(n).ok_or(BAD)?;
                    (false, n)
                }
                _ => return Err(BAD),
            };
            write(position, 3, &u)?;
            transfer
        }
    };
    transfer(state, actor, rest, bump, inbound, amount)?;
    write(state, tag, &p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(key: Pubkey, owner: Pubkey, signer: bool, data: Vec<u8>) -> AccountInfo<'static> {
        AccountInfo::new(
            Box::leak(Box::new(key)),
            signer,
            true,
            Box::leak(Box::new(1)),
            Box::leak(data.into_boxed_slice()),
            Box::leak(Box::new(owner)),
            false,
            0,
        )
    }

    #[test]
    fn two_markets_share_one_index_and_cannot_impersonate_each_other() {
        let program = Pubkey::new_unique();
        let core = Pubkey::new_unique();
        let state = info(Pubkey::new_unique(), program, false, vec![0; 512]);
        let mint = Pubkey::new_unique();
        let vault_owner = Pubkey::find_program_address(&[b"vault", state.key.as_ref()], &program).0;
        let mut data = vec![0; 165];
        data[..32].copy_from_slice(mint.as_ref());
        data[32..64].copy_from_slice(vault_owner.as_ref());
        data[64..72].copy_from_slice(&100u64.to_le_bytes());
        data[108] = 1;
        let vault = info(Pubkey::new_unique(), token::ID, false, data);
        let pool = Pool {
            manager: Pubkey::new_unique(),
            core_authority: core,
            principal: Pubkey::new_unique(),
            total: 100,
            assets: vec![Asset {
                mint,
                vault: vault.key(),
                index: 0,
                reserve: 0,
            }],
        };
        write(&state, PLATFORM_EARN, &pool).unwrap();
        let first = Pubkey::new_unique();
        let second = Pubkey::new_unique();
        let notify = |market: Pubkey, owner: Pubkey, signed_for: Pubkey, signer: bool, n| {
            let key = Pubkey::find_program_address(&[b"hooks", signed_for.as_ref()], &core).0;
            let actor = info(key, Pubkey::default(), signer, vec![]);
            pool_action(
                &program,
                &[
                    state.clone(),
                    actor,
                    vault.clone(),
                    info(market, owner, false, vec![]),
                ],
                Command::Notify(0, n),
            )
        };
        let authority = Pubkey::find_program_address(&[b"hooks", first.as_ref()], &core).0;
        let accounts = [
            state.clone(),
            info(first, core, false, vec![]),
            info(authority, Pubkey::default(), false, vec![]),
        ];
        let quote = |asset| quote_credit(&program, &accounts, asset, 30).unwrap();
        assert_eq!(quote(mint).destination, vault.key());
        assert_eq!(
            quote(Pubkey::new_unique()).reason,
            v2::codes::REASON_ASSET as u8
        );
        let mut invalid = accounts.clone();
        invalid[1] = info(second, core, false, vec![]);
        assert_eq!(
            quote_credit(&program, &invalid, mint, 30).unwrap().reason,
            v2::codes::REASON_INVALID as u8
        );
        notify(first, core, first, true, 30).unwrap();
        assert_eq!(quote(mint).minimum_balance, 30);
        assert!(notify(second, core, first, true, 10).is_err());
        assert!(notify(first, program, first, true, 10).is_err());
        assert!(notify(second, core, second, false, 10).is_err());
        notify(second, core, second, true, 70).unwrap();
        let updated: Pool = read(&state, PLATFORM_EARN).unwrap();
        assert_eq!(updated.assets[0].reserve, 100);
        let mut position = Position {
            shares: 25,
            ..Position::default()
        };
        settle(&updated, &mut position).unwrap();
        assert_eq!(position.owed[0], 25);
        assert!(notify(first, core, first, true, 1).is_err());
        assert!(read::<Pool>(&state, 2).is_err());
    }

    #[test]
    fn only_manager_can_retire_a_drained_market_pool() {
        let id = Pubkey::new_unique();
        let state = info(Pubkey::new_unique(), id, false, vec![0; 512]);
        let manager = info(Pubkey::new_unique(), Pubkey::default(), true, vec![]);
        let stranger = info(Pubkey::new_unique(), Pubkey::default(), true, vec![]);
        let mut pool = Pool {
            manager: manager.key(),
            core_authority: Pubkey::new_unique(),
            principal: Pubkey::new_unique(),
            total: 1,
            assets: vec![Asset {
                mint: Pubkey::new_unique(),
                vault: Pubkey::new_unique(),
                index: 0,
                reserve: 1,
            }],
        };
        let retire = |who: AccountInfo<'static>| process(&id, &[state.clone(), who], &[16]);
        write(&state, 2, &pool).unwrap();
        assert!(retire(manager.clone()).is_err());
        pool.total = 0;
        write(&state, 2, &pool).unwrap();
        assert!(retire(manager.clone()).is_err());
        pool.assets[0].reserve = 0;
        write(&state, PLATFORM_EARN, &pool).unwrap();
        assert!(retire(manager.clone()).is_err());
        write(&state, 2, &pool).unwrap();
        assert!(retire(stranger).is_err());
        retire(manager.clone()).unwrap();
        assert!(retire(manager).is_err());
        let snapshot: Pool = read(&state, 2).unwrap();
        assert_eq!(snapshot.principal, pool.principal);
        assert_eq!(snapshot.total, 0);
    }
}
