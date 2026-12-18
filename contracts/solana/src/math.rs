use anchor_lang::prelude::{borsh, AnchorDeserialize, AnchorSerialize};
mod wide {
    uint::construct_uint! {pub struct Wide(4);}
}
pub(crate) use wide::Wide;
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Default, Debug)]
pub struct Risk {
    pub daily: u16,
    pub maintenance: u16,
    pub reward: u16,
    pub max_lev: u16,
}
impl Risk {
    pub fn valid(&self) -> bool {
        self.max_lev != 0
            && u32::from(self.maintenance) * u32::from(self.max_lev) < 10000
            && self.reward <= 10000
            && self.daily <= 10000
    }
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Default, Debug)]
pub struct Settlement {
    pub loss: bool,
    pub magnitude: [u64; 4],
    pub accrued: [u64; 4],
    pub paid: u64,
    pub fee: u64,
    pub reward: u64,
    pub payout: u64,
    pub deposit: u64,
    pub liquidation: bool,
}
pub fn evaluate(p: &super::Position, price: u128, elapsed: u64, vault: u64) -> Settlement {
    let n = Wide::from(p.margin) * p.lev;
    let magnitude = n * Wide::from(price.abs_diff(p.entry)) / Wide::from(p.entry);
    let loss = (price < p.entry) == p.long && !magnitude.is_zero();
    let accrued = n * p.terms.daily * elapsed / 864000000u64;
    settle(p, n, magnitude, loss, accrued, vault)
}

pub(crate) fn settle(
    p: &super::Position,
    n: Wide,
    magnitude: Wide,
    loss: bool,
    accrued: Wide,
    vault: u64,
) -> Settlement {
    let accrued = if p.rules_version == 2 && p.terms.daily != 0 {
        accrued.max(Wide::from(1u64))
    } else {
        accrued
    };
    let margin = Wide::from(p.margin);
    let (assets, liabilities) = if loss {
        (margin, magnitude + accrued)
    } else {
        (margin + magnitude, accrued)
    };
    let liquidation = assets * 10000u64 <= liabilities * 10000u64 + n * p.terms.maintenance;
    let mut r = Settlement {
        loss,
        magnitude: magnitude.0,
        accrued: accrued.0,
        liquidation,
        ..Default::default()
    };
    if liquidation {
        r.fee = accrued.min(margin).as_u64();
        r.reward = (margin * p.terms.reward / 10000u64)
            .as_u64()
            .min(p.margin - r.fee);
        r.deposit = p.margin - r.fee - r.reward;
    } else {
        if loss {
            r.deposit = magnitude.as_u64()
        } else {
            r.paid = magnitude.min(vault.into()).as_u64()
        }
        let gross = p.margin - r.deposit + r.paid; // margin and available vault share one u64 custody balance
        r.fee = accrued.min(gross.into()).as_u64();
        r.payout = gross - r.fee;
    }
    r
}

#[test]
fn shared_settlements() {
    let rows: Vec<[u64; 16]> =
        serde_json::from_str(include_str!("../../../spec/settlements.json")).unwrap();
    for [margin, l, long, entry, price, scale, elapsed, vault, loss, magnitude, paid, fee, reward, payout, deposit, liq] in
        rows
    {
        let p = super::Position {
            market: Default::default(),
            owner: Default::default(),
            margin,
            lev: l as u16,
            long: long == 1,
            entry: u128::from(entry) * u128::from(scale),
            opened: 0,
            rules_version: 2,
            indexed: false,
            terms: Risk {
                daily: 5,
                maintenance: 200,
                reward: 50,
                max_lev: 10,
            },
        };
        if elapsed == 0 {
            for version in [0, 1, 2] {
                let mut probe = super::Position {
                    rules_version: version,
                    ..p
                };
                assert_eq!(
                    evaluate(&probe, probe.entry, 0, vault).fee,
                    u64::from(version == 2)
                );
                probe.terms.daily = 0;
                assert_eq!(evaluate(&probe, probe.entry, 86400, vault).fee, 0);
            }
        }
        let r = evaluate(&p, u128::from(price) * u128::from(scale), elapsed, vault);
        assert_eq!(
            (
                r.loss,
                r.magnitude,
                r.paid,
                r.fee,
                r.reward,
                r.payout,
                r.deposit,
                r.liquidation
            ),
            (
                loss == 1,
                [magnitude, 0, 0, 0],
                paid,
                fee,
                reward,
                payout,
                deposit,
                liq == 1
            )
        );
        assert_eq!(margin + paid, fee + reward + payout + deposit);
    }
}
