use atomic_trade::{
    math::{evaluate, Risk},
    Position,
};
use serde_json::Value;

#[test]
fn exact_settlement_vectors_and_conservation() {
    let rows: Vec<Value> =
        serde_json::from_str(include_str!("../../../spec/contracts/settlements.json")).unwrap();
    for row in rows {
        let n = |key: &str| row[key].as_str().unwrap().parse::<u64>().unwrap();
        let p = Position {
            market: Default::default(),
            owner: Default::default(),
            margin: n("margin"),
            lev: n("leverage") as u16,
            long: row["long"].as_bool().unwrap(),
            entry: n("entry") as u128,
            opened: 0,
            rules_version: 2,
            indexed: false,
            terms: Risk {
                daily: n("daily") as u16,
                maintenance: n("maintenance") as u16,
                reward: n("rewardBps") as u16,
                max_lev: 10,
            },
        };
        let actual = evaluate(&p, n("price") as u128, n("elapsed"), n("vault"));
        let pnl = row["pnl"].as_str().unwrap().parse::<i128>().unwrap();
        assert_eq!(actual.loss, pnl < 0, "{} loss", row["id"]);
        assert_eq!(
            actual.magnitude,
            [pnl.unsigned_abs() as u64, 0, 0, 0],
            "{} pnl",
            row["id"]
        );
        assert_eq!(
            actual.accrued,
            [n("accrued"), 0, 0, 0],
            "{} accrued",
            row["id"]
        );
        for (key, value) in [
            ("paid", actual.paid),
            ("fee", actual.fee),
            ("reward", actual.reward),
            ("deposit", actual.deposit),
            ("payout", actual.payout),
        ] {
            assert_eq!(value, n(key), "{} {}", row["id"], key);
        }
        assert_eq!(
            actual.liquidation,
            row["liquidation"].as_bool().unwrap(),
            "{} liquidation",
            row["id"]
        );
        assert_eq!(
            u128::from(p.margin) + u128::from(actual.paid),
            u128::from(actual.fee)
                + u128::from(actual.reward)
                + u128::from(actual.deposit)
                + u128::from(actual.payout)
        );
    }
}

#[test]
fn wide_profit_and_fee_narrowing_fail_closed_at_integer_limits() {
    let p = Position {
        market: Default::default(),
        owner: Default::default(),
        margin: u64::MAX,
        lev: 10,
        long: true,
        entry: 1,
        opened: 0,
        rules_version: 2,
        indexed: false,
        terms: Risk {
            daily: 0,
            maintenance: 200,
            reward: 50,
            max_lev: 10,
        },
    };
    let result = evaluate(&p, u128::MAX, 0, 0);
    // Independently expanded (2^64 - 1) * 10 * (2^128 - 2), little-endian limbs.
    assert_eq!(
        result.magnitude,
        [20, 18446744073709551596, 18446744073709551605, 9]
    );
    assert_eq!(result.payout, u64::MAX);
    assert_eq!(result.paid, 0);
    assert!(!result.liquidation);
    let error = atomic_trade::netting::execution_fee(u128::MAX, u128::MAX, 10000).unwrap_err();
    match error {
        anchor_lang::error::Error::AnchorError(e) => assert_eq!(e.error_code_number, 6000),
        other => panic!("unexpected error: {other}"),
    }
    for risk in [
        Risk {
            daily: 10001,
            maintenance: 200,
            reward: 50,
            max_lev: 10,
        },
        Risk {
            daily: 0,
            maintenance: 1000,
            reward: 50,
            max_lev: 10,
        },
        Risk {
            daily: 0,
            maintenance: 200,
            reward: 10001,
            max_lev: 10,
        },
        Risk {
            daily: 0,
            maintenance: 200,
            reward: 50,
            max_lev: 0,
        },
    ] {
        assert!(!risk.valid());
    }
}

#[test]
fn leverage_and_maintenance_are_validated_together() {
    let mut terms = Risk { daily: 0, maintenance: 39, reward: 50, max_lev: 255 };
    assert!(terms.valid());
    terms.maintenance = 40;
    assert!(!terms.valid());
}

#[test]
fn leverage_u16_includes_highest_encodable_value() {
    let mut terms = Risk { daily: 0, maintenance: 0, reward: 0, max_lev: u16::MAX };
    assert!(terms.valid());
    terms.maintenance = 1;
    assert!(!terms.valid());
    terms.max_lev = 0;
    assert!(!terms.valid());
}

#[test]
fn governance_updates_only_the_v2_policy_at_the_leverage_boundary() {
    use anchor_lang::{prelude::*, AccountSerialize, solana_program::hash::hash};
    use atomic_trade::Registry;
    let signer = Pubkey::new_unique();
    let registry_key = Pubkey::new_unique();
    let policy_key = Pubkey::find_program_address(&[b"maintenance_v2", registry_key.as_ref()], &atomic_trade::ID).0;
    let mut registry = Vec::new();
    Registry { governor: signer, nominee: signer, registrar: signer, risk: signer, guardian: signer, finance: signer, treasury: signer }
        .try_serialize(&mut registry).unwrap();
    let account = |key, owner, data: Vec<u8>, signer, writable| AccountInfo::new(
        Box::leak(Box::new(key)), signer, writable, Box::leak(Box::new(1_000_000)),
        data.leak(), Box::leak(Box::new(owner)), false, 0);
    let mut data = hash(b"account:MaintenancePolicyV2").to_bytes()[..8].to_vec();
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&101u16.to_le_bytes());
    data.extend_from_slice(&[1]); // active
    data.resize(13 + 32 + 512, 0);
    let accounts = vec![account(signer, Pubkey::default(), vec![], true, false),
        account(registry_key, atomic_trade::ID, registry, false, false),
        account(policy_key, atomic_trade::ID, data, false, true)].leak();
    let update = |bps: u16| {
        let mut ix = hash(b"global:set_default_maintenance_v2").to_bytes()[..8].to_vec();
        ix.extend_from_slice(&bps.to_le_bytes());
        atomic_trade::entry(&atomic_trade::ID, accounts, &ix)
    };
    update(99).expect("9999 must be accepted using just the policy");
    let snapshot = accounts[2].try_borrow_data().unwrap().to_vec();
    assert_eq!(u16::from_le_bytes(snapshot[8..10].try_into().unwrap()), 99);
    assert!(update(100).is_err());
    assert_eq!(&**accounts[2].try_borrow_data().unwrap(), snapshot.as_slice());
}
