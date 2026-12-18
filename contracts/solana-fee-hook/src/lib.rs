#![allow(unexpected_cfgs)]
use anchor_lang::prelude::*;
use anchor_lang::solana_program::entrypoint::ProgramResult;
use atomic_hook_governance as governance;
use atomic_hook_interface::*;
anchor_lang::solana_program::entrypoint!(process);
pub fn process(id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    if data.first() == Some(&governance::TERMS) {
        return governance::configure(id, accounts, data, Role::Fee);
    }
    let cmd = Command::try_from_slice(data).map_err(|_| BAD)?;
    let state = accounts.first().ok_or(BAD)?;
    if let Command::RunV2(Role::Fee, ctx) = cmd {
        let (p, r) = v2::config(state)?;
        let _rules = r.ok_or(BAD)?;
        check(ctx.revision == p.revision)?;
        let mut items = [v2::Allocation::default(); 3];
        let rates = p.sync.ok_or(BAD)?.splits;
        for (i, item) in items.iter_mut().enumerate() {
            if ctx.post != (i != 0 || ctx.trade.reduced != 0) {
                continue;
            }
            let gross = ctx.trade.fees[i];
            let cut = |rate: u16| bps(gross.into(), rate.into());
            let stake = if ctx.has_shares { cut(rates[i][1])? } else { 0 };
            let platform = cut(rates[i][2])?;
            let earn = cut(p.earn_bps[i])?;
            *item = v2::Allocation {
                gross,
                vault: gross - stake - platform,
                stake,
                platform: platform - earn,
                earn,
            };
        }
        return v2::respond(&ctx, v2::Decision::Fees(items));
    }
    let Command::Run(Role::Fee, post, d) = cmd else {
        return Err(BAD);
    };
    let p: Plan = read(state, 1)?;
    let amount = quote(&p, &d, post)?;
    anchor_lang::solana_program::program::set_return_data(&amount.to_le_bytes());
    Ok(())
}
fn quote(p: &Plan, d: &Trade, post: bool) -> R<u64> {
    let mut sum = 0u64;
    for (i, v) in d.fees.iter().enumerate() {
        if post == (i != 0 || d.reduced != 0) {
            sum = sum
                .checked_add(bps((*v).into(), p.earn_bps[i].into())?)
                .ok_or(BAD)?;
        }
    }
    Ok(sum)
}
