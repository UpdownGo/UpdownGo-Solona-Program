use super::*;
use governance::{Lifecycle, Scope, Settings};

fn template(l: Lifecycle) -> R<Plan> {
    let p = Plan {
        market: Pubkey::default(),
        revision: l.revision,
        before: l.before,
        after: l.after,
        earn_bps: [0; 3],
        max_added: 0,
        reward_rates: [0; 2],
        earn_program: Pubkey::default(),
        earn_state: Pubkey::default(),
        pool_program: Pubkey::default(),
        pool_state: Pubkey::default(),
        sync: None,
    };
    check(
        l.core != Pubkey::default()
            && p.valid()
            && p.before.iter().filter(|s| s.role == Role::Guard).count() <= 1,
    )?;
    Ok(p)
}
pub fn publish(id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let [_, payer, _] = accounts else {
        return Err(BAD);
    };
    let lifecycle = Lifecycle::try_from_slice(&data[1..]).map_err(|_| BAD)?;
    let core = lifecycle.core;
    let p = template(lifecycle)?;
    governance::create(
        id,
        accounts,
        &[
            b"trade",
            core.as_ref(),
            payer.key.as_ref(),
            &p.revision.to_le_bytes(),
        ],
        data,
    )
}
pub fn compile(id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let [_, payer, _, life, inputs @ ..] = accounts else {
        return Err(BAD);
    };
    let scope = Scope::try_from_slice(&data[1..]).map_err(|_| BAD)?;
    let (core, market, revision) = scope;
    let version = revision.to_le_bytes();
    let admin = payer.key.as_ref();
    check(life.owner == id)?;
    let lifecycle: Lifecycle = read(life, governance::LIFECYCLE)?;
    check(
        lifecycle.core == core
            && life.key()
                == Pubkey::find_program_address(
                    &[
                        b"trade",
                        core.as_ref(),
                        admin,
                        &lifecycle.revision.to_le_bytes(),
                    ],
                    id,
                )
                .0,
    )?;
    // Each immutable account has its own revision. Updating one market limit
    // must not require republishing the lifecycle or other hooks' settings.
    let mut p = template(lifecycle)?;
    p.revision = revision;
    p.market = market;
    let mut rules = v2::Rules {
        core,
        guard_mask: 0,
        daily_cap: 0,
        payment_cap: 0,
    };
    let mut inputs = inputs.iter();
    // One input per business role in canonical order, independent of execution order.
    for role in [Role::Guard, Role::Fee, Role::Reward] {
        let Some(step) = p.before.iter().chain(&p.after).find(|s| s.role == role) else {
            continue;
        };
        let input = inputs.next().ok_or(BAD)?;
        check(input.owner == &step.program)?;
        let ((c, m, rev), terms): (Scope, Settings) = read(input, governance::TERMS)?;
        check(c == core && m == market && rev != 0 && terms.role() == role)?;
        check(
            input.key()
                == Pubkey::find_program_address(
                    &[
                        b"terms",
                        core.as_ref(),
                        market.as_ref(),
                        admin,
                        &rev.to_le_bytes(),
                    ],
                    &step.program,
                )
                .0,
        )?;
        match terms {
            Settings::Guard(mask, max) => {
                rules.guard_mask = mask;
                p.max_added = max;
            }
            Settings::Fee(rates, program, state, fees) => {
                p.earn_bps = rates;
                p.earn_program = program;
                p.earn_state = state;
                p.sync = Some(fees);
            }
            Settings::Reward(rates, program, state, daily, payment) => {
                p.reward_rates = rates;
                p.pool_program = program;
                p.pool_state = state;
                rules.daily_cap = daily;
                rules.payment_cap = payment;
            }
        }
    }
    check(inputs.next().is_none() && rules.valid(&p))?;
    let bytes = (v2::PLAN, p, rules).try_to_vec().map_err(|_| BAD)?;
    governance::create(
        id,
        &accounts[..3],
        &[b"plan", market.as_ref(), admin, &version],
        &bytes,
    )
}
