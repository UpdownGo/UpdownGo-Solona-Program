//! V2 keeps V1 instruction and account tags unchanged.
use super::*;
pub const PLAN: u8 = 4;
pub const STATS: u8 = 5;
pub const OPEN: u8 = 1;
pub const ADD: u8 = 2;
pub const INCREASE_LEVERAGE: u8 = 4;
pub const WITHDRAW: u8 = 8;

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy)]
pub struct Rules {
    pub core: Pubkey,
    pub guard_mask: u8,
    pub daily_cap: u64,
    pub payment_cap: u64,
}
impl Rules {
    pub fn valid(&self, p: &Plan) -> bool {
        self.core != Pubkey::default()
            && self.guard_mask < 16
            && p.valid()
            && p.sync.is_some()
            && (self.guard_mask == 0 || p.before.iter().any(|s| s.role == Role::Guard))
    }
}
pub fn config(a: &AccountInfo) -> R<(Plan, Option<Rules>)> {
    let bytes = a.try_borrow_data()?;
    match bytes.first() {
        Some(&1) => Ok((read(a, 1)?, None)),
        Some(&PLAN) => {
            let (p, r) = <(Plan, Rules)>::try_from_slice(&bytes[1..]).map_err(|_| BAD)?;
            check(r.valid(&p))?;
            Ok((p, Some(r)))
        }
        _ => Err(BAD),
    }
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct ContextV2 {
    pub revision: u64,
    pub post: bool,
    pub risk: u8,
    pub actor: Pubkey,
    pub trade: Trade,
    pub has_shares: bool,
    pub liquidation: bool,
    pub mark: u128,
    pub round: u64,
    pub profit: u64,
}
#[derive(AnchorSerialize, AnchorDeserialize, Default, Clone, Copy, Debug, PartialEq)]
pub struct Allocation {
    pub gross: u64,
    pub vault: u64,
    pub stake: u64,
    pub platform: u64,
    pub earn: u64,
}
#[derive(AnchorSerialize, AnchorDeserialize)]
pub enum Decision {
    Guard(bool),
    Fees([Allocation; 3]),
    Reward(u64),
}
#[derive(AnchorSerialize, AnchorDeserialize, Default, Clone, Copy)]
pub struct Stats {
    pub day: i64,
    pub paid_today: u64,
    pub volume: u128,
    pub paid: u128,
    pub count: u64,
}
pub fn stats_key(id: &Pubkey, core: &Pubkey, market: &Pubkey, user: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(
        &[b"rewards", core.as_ref(), market.as_ref(), user.as_ref()],
        id,
    )
}
pub fn respond(ctx: &ContextV2, result: Decision) -> R<()> {
    let bytes = (2u8, ctx.revision, ctx.post, result)
        .try_to_vec()
        .map_err(|_| BAD)?;
    anchor_lang::solana_program::program::set_return_data(&bytes);
    Ok(())
}

// Optional HX02 trailer. The core, never this payload, supplies identity and amounts.
pub const MAX_PAYLOAD: usize = 64;
pub struct Notice<'a> {
    pub kind: u16,
    pub schema: u16,
    pub status: u8,
    pub reason: u16,
    pub detail: u32,
    pub payload: &'a [u8],
}
impl Notice<'_> {
    pub fn append(&self, data: &mut Vec<u8>) -> R<()> {
        check(
            self.kind != 0
                && self.schema != 0
                && self.status <= 4
                && self.payload.len() <= MAX_PAYLOAD,
        )?;
        data.extend_from_slice(b"HX02");
        data.extend_from_slice(&self.kind.to_be_bytes());
        data.extend_from_slice(&self.schema.to_be_bytes());
        data.push(self.status);
        data.extend_from_slice(&self.reason.to_be_bytes());
        data.extend_from_slice(&self.detail.to_be_bytes());
        data.push(self.payload.len() as u8);
        data.extend_from_slice(self.payload);
        Ok(())
    }
}
pub fn notice(data: &[u8]) -> R<Notice<'_>> {
    check(
        (16..=16 + MAX_PAYLOAD).contains(&data.len())
            && &data[..4] == b"HX02"
            && data.len() == 16 + usize::from(data[15])
            && data[8] <= 4,
    )?;
    let word = |i: usize| u16::from_be_bytes([data[i], data[i + 1]]);
    check(word(4) != 0 && word(6) != 0)?;
    Ok(Notice {
        kind: word(4),
        schema: word(6),
        status: data[8],
        reason: word(9),
        detail: u32::from_be_bytes([data[11], data[12], data[13], data[14]]),
        payload: &data[16..],
    })
}

#[test]
fn future_notice_wire_format() {
    let mut bytes = Vec::new();
    Notice {
        kind: 65534,
        schema: 7,
        status: 2,
        reason: 4660,
        detail: 0x01020304,
        payload: &[1, 2, 3],
    }
    .append(&mut bytes)
    .unwrap();
    assert_eq!(
        bytes,
        b"HX02\xff\xfe\x00\x07\x02\x12\x34\x01\x02\x03\x04\x03\x01\x02\x03"
    );
    assert_eq!(notice(&bytes).unwrap().reason, 4660);
    for n in 0..bytes.len() {
        assert!(notice(&bytes[..n]).is_err());
    }
    bytes.resize(81, 0);
    bytes[15] = 65;
    assert!(notice(&bytes).is_err());
}

pub mod codes {
    pub const FAMILY_EXECUTION: u8 = 1;
    pub const FAMILY_DISTRIBUTION: u8 = 2;
    pub const FAMILY_EXTENSION: u8 = 3;
    pub const KIND_GUARD: u16 = 1;
    pub const KIND_EARN: u16 = 2;
    pub const KIND_REWARD: u16 = 3;
    pub const KIND_PLUGIN: u16 = 4;
    pub const STATUS_SUCCESS: u8 = 0;
    pub const STATUS_PARTIAL: u8 = 1;
    pub const STATUS_SKIPPED: u8 = 2;
    pub const STATUS_FAILED: u8 = 3;
    pub const STATUS_REJECTED: u8 = 4;
    pub const REASON_PAID: u16 = 0;
    pub const REASON_BALANCE: u16 = 1;
    pub const REASON_MISSING: u16 = 2;
    pub const REASON_FROZEN: u16 = 3;
    pub const REASON_LIMIT: u16 = 4;
    pub const REASON_NO_STAKE: u16 = 5;
    pub const REASON_ZERO: u16 = 6;
    pub const REASON_INVALID: u16 = 7;
    pub const REASON_ASSET: u16 = 8;
    pub const REASON_TRANSFER: u16 = 9;
    pub const REASON_HOOK: u16 = 10;
    pub const REASON_CAPACITY: u16 = 11;
    pub const REASON_RENT: u16 = 12;
    pub const REASON_RISK: u16 = 600;
}
