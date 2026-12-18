#![allow(unexpected_cfgs)]
use anchor_lang::prelude::*;
use anchor_lang::solana_program::entrypoint::ProgramResult;
use atomic_hook_governance as governance;
use atomic_hook_interface::*;
anchor_lang::solana_program::entrypoint!(process);
pub fn process(id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    if data.first() == Some(&governance::TERMS) {
        return governance::configure(id, accounts, data, Role::Reward);
    }
    let cmd = Command::try_from_slice(data).map_err(|_| BAD)?;
    let state = accounts.first().ok_or(BAD)?;
    let d = match cmd {
        Command::InitStats(core, market, user) => return init(id, accounts, core, market, user),
        Command::RunV2(Role::Reward, c) => return stateful(id, accounts, c, None),
        Command::Record(c, n) => return stateful(id, accounts, c, Some(n)),
        Command::Run(Role::Reward, true, d) => d,
        _ => return Err(BAD),
    };
    let p: Plan = read(state, 1)?;
    let amount = quote(&p, &d).unwrap_or(0);
    anchor_lang::solana_program::program::set_return_data(&amount.to_le_bytes());
    Ok(())
}
fn quote(p: &Plan, d: &Trade) -> R<u64> {
    bps(d.volume, p.reward_rates[0])?
        .checked_add(bps(d.loss.into(), p.reward_rates[1])?)
        .ok_or(BAD)
}

fn init(
    id: &Pubkey,
    accounts: &[AccountInfo],
    core: Pubkey,
    market: Pubkey,
    user: Pubkey,
) -> ProgramResult {
    use anchor_lang::solana_program::{
        program::{invoke, invoke_signed},
        system_instruction as sys,
    };
    let [a, payer, system] = accounts else {
        return Err(BAD);
    };
    let (key, bump) = v2::stats_key(id, &core, &market, &user);
    check(a.key() == key && a.data_is_empty() && payer.is_signer && system.key() == System::id())?;
    let size = 1 + v2::Stats::default().try_to_vec().map_err(|_| BAD)?.len();
    let rent = Rent::get()?
        .minimum_balance(size)
        .saturating_sub(a.lamports());
    if rent > 0 {
        invoke(&sys::transfer(payer.key, a.key, rent), accounts)?;
    }
    let seeds: &[&[u8]] = &[
        b"rewards",
        core.as_ref(),
        market.as_ref(),
        user.as_ref(),
        &[bump],
    ];
    invoke_signed(&sys::allocate(a.key, size as u64), accounts, &[seeds])?;
    invoke_signed(&sys::assign(a.key, id), accounts, &[seeds])?;
    write(a, v2::STATS, &v2::Stats::default())
}
fn stateful(
    id: &Pubkey,
    accounts: &[AccountInfo],
    ctx: v2::ContextV2,
    paid: Option<u64>,
) -> ProgramResult {
    let [config, state, rest @ ..] = accounts else {
        return Err(BAD);
    };
    let (p, r) = v2::config(config)?;
    let r = r.ok_or(BAD)?;
    check(
        ctx.post
            && ctx.revision == p.revision
            && state.owner == id
            && state.key() == v2::stats_key(id, &r.core, &p.market, &ctx.trade.owner).0,
    )?;
    let mut s: v2::Stats = read(state, v2::STATS)?;
    let day = Clock::get()?.unix_timestamp.div_euclid(86400);
    if day > s.day {
        s.day = day;
        s.paid_today = 0;
    }
    let amount = quote(&p, &ctx.trade)
        .unwrap_or(0)
        .min(r.payment_cap)
        .min(r.daily_cap.saturating_sub(s.paid_today));
    if let Some(actual) = paid {
        let [auth] = rest else { return Err(BAD) };
        check(
            auth.is_signer
                && auth.key()
                    == Pubkey::find_program_address(
                        &[b"reward-state", p.market.as_ref(), id.as_ref()],
                        &r.core,
                    )
                    .0,
        )?;
        check(actual <= amount)?;
        s.paid_today += actual;
        s.volume = s.volume.saturating_add(ctx.trade.volume);
        s.paid = s.paid.saturating_add(actual.into());
        s.count = s.count.saturating_add(1);
        write(state, v2::STATS, &s)
    } else {
        v2::respond(&ctx, v2::Decision::Reward(amount))
    }
}
