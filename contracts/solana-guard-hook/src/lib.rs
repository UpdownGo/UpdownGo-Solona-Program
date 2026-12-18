#![allow(unexpected_cfgs)]
use anchor_lang::prelude::*;
use anchor_lang::solana_program::entrypoint::ProgramResult;
use atomic_hook_governance as governance;
use atomic_hook_interface::*;
anchor_lang::solana_program::entrypoint!(process);
pub fn process(id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    if data.first() == Some(&governance::TERMS) {
        return governance::configure(id, accounts, data, Role::Guard);
    }
    let cmd = Command::try_from_slice(data).map_err(|_| BAD)?;
    let state = accounts.first().ok_or(BAD)?;
    if let Command::RunV2(Role::Guard, ctx) = cmd {
        let (p, r) = v2::config(state)?;
        let rules = r.ok_or(BAD)?;
        check(ctx.revision == p.revision)?;
        check(!ctx.post)?;
        let denied = rules.guard_mask & ctx.risk != 0
            && (ctx.risk >= v2::INCREASE_LEVERAGE || ctx.trade.added > p.max_added);
        return v2::respond(&ctx, v2::Decision::Guard(denied));
    }
    let Command::Run(Role::Guard, false, d) = cmd else {
        return Err(BAD);
    };
    let p: Plan = read(state, 1)?;
    let amount = quote(&p, &d)?;
    anchor_lang::solana_program::program::set_return_data(&amount.to_le_bytes());
    Ok(())
}
fn quote(p: &Plan, d: &Trade) -> R<u64> {
    Ok(u64::from(d.added > p.max_added))
}
