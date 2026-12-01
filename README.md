# UpdownGo Solana Program

Solana (Anchor) program for UpdownGo: **isolated-margin leverage trading settled entirely in the market's quote token**, with no order book and no counterparty. Traders post margin in the quote token (for example WSOL); every profit, loss, management fee and liquidation reward is paid in that same token; and each market pays profit only from its own custody. On top of that core the program implements **unpaid-profit staking**, **per-order builder fees**, **take-profit / stop-loss tiers**, **per-wallet leverage preferences** and **registry-scoped governance**.

This repository is the program source only: no clients, deployment tooling, deployment metadata or keys.

**License.** PolyForm Noncommercial 1.0.0. Research, study and other noncommercial use, including modifications for noncommercial purposes, is permitted. Commercial use of this code, or of modified versions of it, is not. See [LICENSE](LICENSE).

## Mechanism

### Markets and custody

A `Market` (PDA seeds `["market", admin, base, quote]`) owns one SPL token account, `custody` (`["custody", market]`), which is the only place quote tokens move through. Its balance is tracked as three logical pots:

| Pot | Field | Grows from | Spent on |
|---|---|---|---|
| Collateral | `collateral` | margins of open positions | returned when positions exit |
| Vault | `vault` | `fund`, every realized loss, the vault share of fees | the **only** source of payable profit |
| Fees | `fees` | platform share of collected fees | `collect_fees` to the treasury |

Each market is independent: a profit is paid only from that market's vault, and a profit the vault cannot cover is **unpaid profit**, which becomes staking shares (below) rather than being minted from elsewhere. Every exit preserves the balance: *released margin + profit paid = trader payout + fees + liquidation reward + deposit back into the vault*.

A market is either **unmanaged** (created by an admin with `create`) or **managed** (activated through the registry with `activate_new` / `activate_v2`, which pins it as the current market of a registered pair and hands it to registry roles). New exposure is refused on a paused market; reducing or exiting stays possible.

### Net positions and orders

Each (market, owner) pair has one `NetPosition` (`["net", market, owner]`): a `Position` snapshot (`margin`, `lev`, `long`, `opened`, entry price, `Risk` terms), the integer `quantity` (scaled by 10³⁰), the open `cost`, the accrued-fee `fee_numerator`, a `pnl_remainder` that carries fractional PnL across partial exits, a `version` and a `round`.

Orders are market orders filled at the current **mark price**; nothing rests on chain.

| Instruction | Effect |
|---|---|
| `preview_order` / `submit_order` | Open, add to, reduce or flip the net position (`OrderArgs`: `quantity`, `buy`, `leverage`, `limit`, `deadline`, `max_debit`). Preview returns the `NetFill` without moving funds. |
| `preview_builder_order` / `submit_builder_order`, `preview_reduce_builder_order` / `reduce_builder_order` | Same, plus a trader-signed builder fee rate (`fee_tenths_bps`) paid to a builder's quote token account. |
| `preview_reduce_order` / `reduce_order` | **Reduce-only** exit bound to a position `round`: it only shrinks the current position and never flips it; an oversized quantity is clamped and a stale round fails. |
| `preview_margin` / `adjust_margin` | Add or withdraw margin (`delta`) at unchanged leverage; a withdrawal must keep margin ≥ cost / max leverage. |
| `adjust_leverage` | Re-lever the existing position; reprices its maintenance terms. |
| `preview_net` | Current settlement of a net position. |
| `liquidate_net` | Permissionless liquidation (below). |

Filling rules (`netting.rs`):

- Added quantity costs `⌈quantity × mark / 10³⁰⌉` on buys and `⌊quantity × mark / 10³⁰⌋` on sells, and requires margin `⌈cost / leverage⌉`; the entry price is the cost-weighted average.
- An order in the position's direction adds to it. An opposite order first **reduces** (realizing PnL and fees on that slice) and only then opens the remainder as a **new round** (`round += 1`), which reduce-only orders and TP/SL tiers bind to.
- The management fee accrues every second the position is open: `fee_numerator += cost × daily_bps × elapsed`.
- `limit`, `deadline` and `max_debit` (the largest tolerated net wallet outflow) are enforced, and whatever is left open must stand above its maintenance line or the whole order fails (`Fault::Exit`).

### Mark price (`prices.rs`, `pump.rs`)

Governance picks one of three sources: a **publisher** pushing prices with `publish` (accepted for 60 seconds); **Pyth** `PriceUpdateV2` feeds via `set_price_policy`, a numerator plus optional denominator feed (so BTC/USDC is BTC/USD ÷ USDC/USD) with `max_age` and `max_conf_bps` limits; or the **PumpSwap** spot pool (`bind_pump`, WSOL-quoted markets only), priced from the pool's reserves. Every price is a positive integer scaled by 10¹⁸ and below 2⁹⁶. TWAP sampling is retired: `sample_pump` always fails.

### Settlement and liquidation (`math.rs`, `netting.rs`)

With margin `A`, open cost `N`, mark price `P`, seconds held `t`:

| Quantity | Rule |
|---|---|
| Unrealized PnL `U` | long: `(quantity × P − N × 10³⁰) / 10³⁰`; short: its negative. Fractional dust is carried in `pnl_remainder` across partial exits and truncated at the final exit. |
| Accrued management fee `F` | `⌊N × daily_bps × t / 86 400 000⌋`, and at least one base unit when the daily rate is non-zero |
| Liquidation | `(A + U − F) × 10 000 ≤ N × maintenance_bps` |
| Payable profit `G` | voluntary exit: `min(max(U, 0), vault)`; liquidation: `0` |
| Unpaid profit `X` | `max(U, 0) − G` on a voluntary exit; becomes staking shares |

**Voluntary exit.** The loss `D = max(−U, 0)` goes to the vault. `H = A + G − D`; the management fee takes `min(F, H)`; then the close fee and builder fee, each capped by what is left; the remainder is paid to the trader.

**Liquidation** (`liquidate_net`, callable by anyone who supplies a quote wallet). The management fee is taken from the margin first, then the liquidator's reward `min(⌊A × reward_bps / 10 000⌋, remaining margin)`; the rest of the margin goes to the vault. The trader receives nothing, and a gap through the margin never produces a negative balance. Liquidation has no version parameter: it acts on the net position as it stands at execution time.

```mermaid
flowchart LR
    wallet["Trader wallet"] -->|"open: margin, open fee, builder fee"| margin["collateral"]
    margin -->|"exit: released margin"| settle["Settlement"]
    vault["vault"] -->|"payable profit G"| settle
    settle -->|"net payout"| wallet
    settle -->|"loss D"| vault
    settle -->|"management + close fee, split"| vault
    settle -->|"management + close fee, split"| fees["fees"]
    settle -.->|"unpaid profit X as shares"| stake["Stake pool"]
    stake -->|"redeem_stake"| wallet
    keeper["Liquidator"] -->|"liquidate_net"| margin
    margin -->|"reward"| keeper
    margin -->|"remaining margin"| vault
    fees -->|"collect_fees"| treasury["Treasury"]
```

Legacy per-position `Position` accounts can still be previewed, closed and liquidated (`preview`, `close`, `liquidate`) and folded into the net model with `index_legacy`; opening new ones is disabled.

### Fees and revenue split (`fees.rs`, `registry.rs`)

| Fee | Charged on | Paid from |
|---|---|---|
| Open fee `open_bps` | notional added | trader's wallet |
| Close fee `close_bps` | notional reduced, capped at the payout | settlement proceeds |
| Management fee `daily` bps per day | open cost, accrued per second | settlement proceeds |
| Builder fee `fee_tenths_bps` (1 unit = 0.001 % of notional) | per order, trader-signed, capped by the market's builder cap (default 100 = 0.1 %) | wallet and proceeds, straight to the builder |

Open fee, close fee and management fee each carry a `FeeSplit { vault, stake, platform }` in basis points summing to 10 000 (default 0 / 0 / 100, i.e. all platform), set as a registry default and overridable per market (`set_default_item_fee_split`, `set_pool_item_fee_split`). Stake and platform amounts round down; the remainder, including dust, goes to the vault. Realized losses go to the vault except the market's `stake_bps` share, which is reserved for stakers while shares exist. The platform share accumulates in `fees` until the finance role calls `collect_fees`, which pays the registry treasury's token account.

### Unpaid-profit staking (`stake.rs`)

Once governance enables staking on a market (`set_stake_revenue`), unpaid profit `X` is minted into **non-transferable** shares: `X × 10¹⁸` into an empty pool, otherwise `⌊X × S / (P + C)⌋` for pool shares `S`, principal `P` and reserved cash `C`. Pool state is `shares`, `principal`, `cash` and a cumulative per-share revenue `index` (precision 10³⁶). Every stake revenue `r` (the stake share of fees plus the loss share) does `index += ⌊r × 10³⁶ / S⌋`, so crediting is O(1) however many holders there are.

`redeem_stake(minimum)` pays `earned + ⌊shares × (index − user_index) / 10³⁶⌋` and **exits**: all of the holder's shares and principal are burned and the balance account is closed. When the last holder leaves, leftover cash returns to the vault and the pool resets. Shares entitle their holder to earned revenue only; principal is never promised back.

### Take-profit / stop-loss tiers (`conditional.rs`)

An owner attaches tiers to the **current round** of a net position with `set_conditional_tier` (`quantity`, `take_profit`, `stop_loss`, `accepts_shares`, under a `revision`), or with `attach_conditional_tier`, signed in the same transaction as the order that produced the round. Reserved quantity cannot exceed the position. Once the mark crosses a trigger, anyone can call `execute_conditional_tier(revision)`: it reduces the position by the tier quantity at mark, settles that slice like a voluntary exit (a take-profit completes with unpaid profit only if the tier accepts shares and staking is enabled) and closes the tier account. Tiers of an older round are void (`Fault::PositionRound`); `cancel_conditional_tier` removes one.

### Leverage preferences (`leverage.rs`)

Governance or the risk role sets a market default leverage (`set_market_leverage_default`); each wallet overrides it with `set_user_leverage_preference(leverage, expected_revision)`. `effective_leverage` resolves user → market default → 2, all bounded by the market's `max_lev`.

### Risk terms and maintenance margin (`math.rs`, `maintenance.rs`, `maintenance_v2.rs`, `risk_migration.rs`)

`Risk { daily, maintenance, reward, max_lev }` is valid only when `max_lev ≠ 0`, `maintenance × max_lev < 10 000`, `reward ≤ 10 000` and `daily ≤ 10 000`, so the maintenance margin can never exceed the initial margin at maximum leverage. Terms are snapshotted into a position when it opens: the daily fee and reward rates stay fixed for that position, while leverage adjustments reprice its maintenance rate and max leverage.

Maintenance margin (v2) has a registry-wide default (`set_default_maintenance_v2`) and an optional per-market override (`set_market_risk_v2`). Markets inheriting the default are counted by max leverage in `MaintenanceBucket` accounts, and the policy tracks the highest inheriting leverage, so the default can only move while `default_bps × highest_leverage < 10 000`. `begin_maintenance_migration`, `migrate_maintenance_market` and `finish_maintenance_migration` move a registry off the v1 policy; `migrate_risk_account` deterministically expands accounts created before leverage became `u16`.

### Governance (`registry.rs`, `lib.rs`)

`init_registry` creates the `Registry` (`["registry", founder]`) with the founder as governor and a treasury address. Governance transfer is two-step: `nominate`, then `accept_governance`.

| Role | Powers |
|---|---|
| governor | everything below, plus `set_treasury`, fee-split defaults, maintenance defaults, `assign_role` |
| registrar | assets (`register_asset`, `set_collateral`), pairs (`register_pair`), market activation |
| risk | market risk terms, trading fees, builder cap, publisher, price policy, staking enablement, leverage defaults |
| guardian | pause and resume (`set_paused`) |
| finance | `collect_fees` to the treasury |

`fund` is permissionless: anyone can add quote tokens to a market's vault. A market's own admin keeps `configure` and `withdraw_fees` only while the market is unmanaged.

### Precision and safety

All products use a 256-bit wide integer (`uint`), arithmetic is checked, and release builds keep overflow checks on. Every ratio floors, fees round down per item, and any narrowing to `u64` / `u128` that does not fit fails closed with `Fault::Terms`. Program errors: `Terms` (6000), `Price` (6001), `Denied` (6002), `Exit` (6003, position at or below maintenance), `PositionRound` (6004), `ReduceOnly` (6005).

## Layout

| File | Responsibility |
|---|---|
| `src/lib.rs` | entry point, every instruction, `Market` / `Position`, custody transfers, errors |
| `src/netting.rs` | `NetPosition`, order execution, reduce-only, net liquidation |
| `src/math.rs` | `Risk`, `Settlement`, wide-integer settlement evaluation |
| `src/stake.rs` | unpaid-profit staking pool and balances |
| `src/fees.rs` | per-item fee splits and their account layout |
| `src/conditional.rs` | take-profit / stop-loss tiers |
| `src/leverage.rs` | leverage defaults and wallet preferences |
| `src/prices.rs`, `src/pump.rs` | Pyth feed pricing, PumpSwap spot pricing |
| `src/registry.rs` | registry, assets, pairs, market membership, default fee split |
| `src/maintenance.rs`, `src/maintenance_v2.rs`, `src/risk_migration.rs` | maintenance-margin policies, their migration, account upgrades |
| `src/events.rs` | event structs |
| `spec/settlements.json` | settlement vectors read by the unit tests in `src/math.rs` |
