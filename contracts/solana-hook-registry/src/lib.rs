#![allow(unexpected_cfgs)]
use anchor_lang::prelude::*;
use anchor_lang::solana_program::entrypoint::ProgramResult;
use atomic_hook_governance as governance;
use atomic_hook_interface::*;
anchor_lang::solana_program::entrypoint!(process);
mod governance_plan;
pub fn process(id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    match data.first() {
        Some(&governance::LIFECYCLE) => return governance_plan::publish(id, accounts, data),
        Some(&governance::COMPILE) => return governance_plan::compile(id, accounts, data),
        _ => (),
    }
    let cmd = Command::try_from_slice(data).map_err(|_| BAD)?;
    let state = accounts.first().ok_or(BAD)?;
    let (p, rules) = match cmd {
        Command::Publish(p) => (p, None),
        Command::PublishV2(p, r) => {
            check(r.valid(&p))?;
            (p, Some(r))
        }
        _ => return Err(BAD),
    };
    use anchor_lang::solana_program::{
        program::{invoke, invoke_signed},
        system_instruction as system,
    };
    let [_, payer, sys] = accounts else {
        return Err(BAD);
    };
    check(payer.is_signer && state.data_is_empty() && sys.key() == System::id() && p.valid())?;
    let version = p.revision.to_le_bytes();
    let seeds: &[&[u8]] = &[b"plan", p.market.as_ref(), payer.key.as_ref(), &version];
    let (key, bump) = Pubkey::find_program_address(seeds, id);
    check(state.key() == key)?;
    let signed: &[&[u8]] = &[
        b"plan",
        p.market.as_ref(),
        payer.key.as_ref(),
        &version,
        &[bump],
    ];
    let needed = Rent::get()?
        .minimum_balance(data.len())
        .saturating_sub(state.lamports());
    if needed > 0 {
        invoke(&system::transfer(payer.key, state.key, needed), accounts)?;
    }
    invoke_signed(
        &system::allocate(state.key, data.len() as u64),
        accounts,
        &[signed],
    )?;
    invoke_signed(&system::assign(state.key, id), accounts, &[signed])?;
    if let Some(r) = rules {
        write(state, v2::PLAN, &(p, r))
    } else {
        write(state, 1, &p)
    }
}
