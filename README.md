# UpdownGo Solana programs

UpdownGo settles isolated-margin trades in each market's quote token. Traders trade at a mark price without an order book. Each market pays profits from its own vault. Optional hooks apply trade limits, fees and rewards.

This public review snapshot contains eight on-chain programs, three shared Rust libraries and their host test fixtures. The last source change to the Solana contracts was `bad1a7e051fa9eed74825b8cc5611fbcde59bf30`. The only edits to the imported contracts translate the `PositionRound` and `ReduceOnly` messages into English. Their error codes remain 6004 and 6005. The snapshot excludes clients, deployment scripts, keys and deployed binaries. It makes no claim of equivalence to a specific deployment.

Licensed under [PolyForm Noncommercial 1.0.0](LICENSE).

## Review map

Start with [the trading entry points](contracts/solana/src/lib.rs). The table follows calls from the core into the other programs. Each crate keeps its own manifest and lockfile.

| Crate | What to review |
|---|---|
| [solana](contracts/solana/src) | Market custody, order execution, settlement, risk, governance and calls to other programs |
| [solana-price-interface](contracts/solana-price-interface/src) | Shared pricing request and response encoding |
| [solana-pricing](contracts/solana-pricing/src) | Price policies, provider accounts, source validation and mark calculation |
| [solana-hook-interface](contracts/solana-hook-interface/src) | Shared account layouts, commands and V2 decisions |
| [solana-hook-governance](contracts/solana-hook-governance/src) | Governance inputs and compilation of V2 plans |
| [solana-hook-registry](contracts/solana-hook-registry/src) | Hook registration and plan publication |
| [solana-guard-hook](contracts/solana-guard-hook/src) | Pre-trade checks on risk and added exposure |
| [solana-fee-hook](contracts/solana-fee-hook/src) | Fee calculations before and after execution |
| [solana-reward-hook](contracts/solana-reward-hook/src) | Reward decisions and state updates |
| [solana-reward-pool](contracts/solana-reward-pool/src) | Funding and authorized reward payments |
| [solana-stake-earn](contracts/solana-stake-earn/src) | Earn positions, revenue credits and shared pool accounting |

## Build and test

Use Rust and Cargo for host tests. Run these commands from the repository root. The core manifest has moved to `contracts/solana/Cargo.toml`. A shared target directory lets Cargo reuse build artifacts across the independent crates.

```sh
set -e
export CARGO_TARGET_DIR="$PWD/target"
for manifest in contracts/solana*/Cargo.toml; do
  cargo test --locked --manifest-path "$manifest"
done
```

The core runs [unit vectors](spec/settlements.json) and [host tests](tests/contracts/solana/host.rs) covering [settlement conservation](spec/contracts/settlements.json), integer limits and maintenance rules. Pricing tests use the [Phoenix fixture](spec/fixtures/phoenix-equity.json). Some crates only have compilation checks. These tests do not execute transactions on a validator.

To build the eight SBF binaries, install the Solana CLI with `cargo-build-sbf`. The following loop skips the three library-only crates.

```sh
set -e
export CARGO_TARGET_DIR="$PWD/target"
for manifest in contracts/solana*/Cargo.toml; do
  grep -q cdylib "$manifest" || continue
  cargo build-sbf --manifest-path "$manifest" -- --locked
done
```

The [core build script](contracts/solana/build.rs) reads `SOLANA_PROGRAM_ID`. The [pricing build script](contracts/solana-pricing/build.rs) reads the same value for the core and `SOLANA_PRICING_PROGRAM_ID` for itself. Leave both unset for the compiled defaults. Pricing also embeds the [legacy DEX configuration](contracts/solana-pricing/config/dex-v1.json).

## Mechanism

### Markets and custody

A `Market` (PDA seeds `["market", admin, base, quote]`) owns one SPL token account, `custody` (`["custody", market]`), for core settlement. The market tracks three balances. When staking is enabled, the stake pool also tracks reserved cash in custody.

| Pot | Field | Grows from | Spent on |
|---|---|---|---|
| Collateral | `collateral` | margins of open positions | returned when positions exit |
| Vault | `vault` | `fund`, every realized loss, the vault share of fees | the **only** source of payable profit |
| Fees | `fees` | platform share of collected fees | `collect_fees` to the treasury |

Each market is independent: a profit is paid only from that market's vault, and a profit the vault cannot cover is **unpaid profit**, which can become staking shares when staking is enabled. The core settlement identity is *released margin + profit paid = trader payout + fees + liquidation reward + deposit back into the vault*.

A market is either **unmanaged** (created by an admin with `create`) or **managed** (activated through the registry with `activate_new` / `activate_v2`, which pins it as the current market of a registered pair and hands it to registry roles). New exposure is refused on a paused market; reducing or exiting stays possible.

### Net positions and orders

Each (market, owner) pair has one `NetPosition` (`["net", market, owner]`): a `Position` snapshot (`margin`, `lev`, `long`, `opened`, entry price, `Risk` terms), the integer `quantity` (scaled by 10³⁰), the open `cost`, the accrued-fee `fee_numerator`, a `pnl_remainder` that carries fractional PnL across partial exits, a `version` and a `round`.

Orders execute at the current **mark price**. Ordinary orders require `version = 0`. Adjustments must match the current position version. A reduce-only request must carry the current nonzero round. For legacy positions with round zero, review `initialize_position_round` before submitting a reduction.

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

- Added quantity costs `⌈quantity × mark / 10³⁰⌉` on buys and `⌊quantity × mark / 10³⁰⌋` on sells, and requires margin `⌈cost / leverage⌉`; the entry price is the total cost scaled by 10³⁰ and divided by total quantity.
- An order in the position's direction adds to it. An opposite order first **reduces** (realizing PnL and fees on that slice) and only then opens the remainder as a **new round** (`round += 1`), which reduce-only orders and TP/SL tiers bind to.
- The management fee accrues every second the position is open: `fee_numerator += cost × daily_bps × elapsed`.
- `limit`, `deadline` and `max_debit` (the largest tolerated net wallet outflow) are enforced, and whatever is left open must stand above its maintenance line or the whole order fails (`Fault::Exit`).

### Mark price

[prices.rs](contracts/solana/src/prices.rs) selects the pricing path from the market account layout. For a migrated market, it verifies the registry pricing configuration, executable program, market and policy PDA before calling the pricing program. A rejected routed price fails the instruction. There is no fallback to a local price.

Use `resolve_mark_price_accounts_v1` to trace account discovery and [read_mark_v1](contracts/solana-pricing/src/lib.rs) to trace execution. The pricing program includes publisher and oracle feeds, Scope, Chainlink, Doves, Phoenix, DEX pools and Pump cross rates. Review the applicable policy and source-specific checks alongside any configured price floors and supply guard.

Older layouts retain the local publisher, feed policy and PumpSwap paths. The retired `sample_pump` instruction returns `Fault::Price`.

### Trade hooks and rewards

Governance binds a market to a hook plan through `bind_hooks`. For `submit_hook_order_v2`, the first `hook_accounts` remaining accounts belong to the hook session. The program checks the supplied revision and SHA-256 digest against the plan before executing the order. Other paths, including legacy exits, use [split_suffix](contracts/solana/src/hooks.rs) to separate hook accounts from pricing and settlement accounts.

Follow [execute_with_hooks](contracts/solana/src/netting.rs) into [Session::run](contracts/solana/src/hooks.rs) to review pre-trade decisions, settlement and post-trade payments. For reward account creation, see [reward_init.rs](contracts/solana/src/hooks/reward_init.rs). Compare requested, actual and unpaid amounts in `HookEventV3` when reviewing distributions. A successful trade alone does not establish that a reward was paid.

The reward pool pays from a funded token vault. Platform Earn can credit multiple authorized markets to one pool. Its accounts and revenue index are separate from the per-market unpaid-profit shares described below.

### Settlement and liquidation (`math.rs`, `netting.rs`)

With margin `A`, open cost `N`, mark price `P`, seconds held `t`:

| Quantity | Rule |
|---|---|
| Unrealized PnL `U` | long: `(quantity × P − N × 10³⁰) / 10³⁰`; short: its negative. Fractional dust is carried in `pnl_remainder` across partial exits and truncated at the final exit. |
| Accrued management fee `F` | `⌊N × daily_bps × t / 864 000 000⌋`, for constant cost. V2 applies a one-unit minimum for a nonzero daily rate on full settlement. Partial reductions carry fractional fees forward |
| Liquidation | `(A + U − F) × 10 000 ≤ N × maintenance_bps` |
| Payable profit `G` | voluntary exit: `min(max(U, 0), vault)`; liquidation: `0` |
| Unpaid profit `X` | `max(U, 0) − G` on a voluntary exit; becomes shares if staking is enabled |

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

Legacy per-position `Position` accounts can still be previewed, closed and liquidated (`preview`, `close`, `liquidate`) and accounted for with `index_legacy`; opening new ones is disabled.

### Fees and revenue split (`fees.rs`, `registry.rs`)

| Fee | Charged on | Paid from |
|---|---|---|
| Open fee `open_bps` | notional added | trader's wallet |
| Close fee `close_bps` | notional reduced, capped at the payout | settlement proceeds |
| Management fee `daily` bps per day | open cost, accrued per second | settlement proceeds |
| Builder fee `fee_tenths_bps` (1 unit = 0.001 % of notional) | per order, trader-signed, capped by the market's builder cap (default 100 = 0.1 %) | wallet and proceeds, straight to the builder |

Open fee, close fee and management fee each carry a `FeeSplit { vault, stake, platform }` in basis points summing to 10 000 (default 0 / 0 / 10 000, i.e. all platform), set as a registry default and overridable per market (`set_default_item_fee_split`, `set_pool_item_fee_split`). Stake and platform amounts round down; the remainder, including dust, goes to the vault. Realized losses go to the vault except the market's `stake_bps` share, which is reserved for stakers while shares exist. The platform share accumulates in `fees` until the finance role calls `collect_fees`, which pays the registry treasury's token account.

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

[math.rs](contracts/solana/src/math.rs) uses 256-bit integers for settlement. [netting.rs](contracts/solana/src/netting.rs) handles rounding for added exposure and carries remainders across reductions. Release profiles enable overflow checks. The core errors are `Terms` (6000), `Price` (6001), `Denied` (6002), `Exit` (6003), `PositionRound` (6004) and `ReduceOnly` (6005).
