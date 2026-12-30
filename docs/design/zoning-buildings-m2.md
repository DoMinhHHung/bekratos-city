# Zoning and Buildings — M2 (Headless Simulation)

**Design status:** Accepted implementation contract  
**Milestone:** M2 — Zoning and Buildings  
**Owner:** `crates/bekratos-sim`  
**Prerequisite:** M1b is accepted and merged to `main` (PR #8, merge commit `ccbb0ddc5d82ab6d169ac72877013b3119ca2119`; CI run #109 passed 7/7).

This document is the implementation contract for M2. PR A implements the authoritative,
headless simulation in `bekratos-sim`. PR B is a separate game-crate presentation and input
projection based on PR A. Neither PR may add features outside the scope below.

## 1. Scope and non-goals

M2 adds:
- A global, integer-millimetre cell grid and deterministic road-relative zoning eligibility.
- Rectangle zone/clear commands with one correlated result per command.
- Incremental zoning reconciliation after road-network revisions.
- A versioned, validated building catalog loaded from RON.
- Deterministic construction, occupancy, and level-upgrade lifecycle.
- Cell-level change notifications for presentation.

M2 does not add demand, economy, citizens, land ownership, multi-cell buildings, road-aligned
rotation, terrain, persistence, a spatial index, or random-number generation. Land ownership is
deferred to M5. Every building is axis-aligned to the global cell grid and occupies exactly one
cell.

The simulation tick is **10 Hz**, as selected by the repository owner. Authoritative geometry and
all lifecycle decisions are deterministic and independent of render FPS.

## 2. Cell grid and map bounds

All authoritative coordinates are signed integer millimetres. The global cell size is:

`CELL_SIZE_MM = 8_000`

A world position maps to a cell using Euclidean division:

`CellId { x: pos.x.div_euclid(8_000), z: pos.z.div_euclid(8_000) }`

This rule applies unchanged to negative coordinates. A cell `(x, z)` covers the half-open
horizontal square `[x*8_000, (x+1)*8_000) × [z*8_000, (z+1)*8_000)`; its geometric boundary
for distance calculations includes all four edges. Its centre is
`(x*8_000 + 4_000, z*8_000 + 4_000)`.

Only cells wholly inside the inclusive world bounds are valid. With
`ROAD_WORLD_BOUND_MM = 16_000_000`, both lower corners and upper boundaries must remain within
`[-16_000_000, +16_000_000]` on both horizontal axes. Consequently, valid cell indices are
`-2_000..=1_999` on each axis.

Cell IDs derive `Copy`, `Eq`, `Ord`, and `Hash`. Declare fields in this order:
`x` then `z`; derived `Ord` therefore sorts by x first, then z. This order is part of the
public deterministic ordering contract.

## 3. Road-relative zone eligibility

The simulation owns and exports:

`ROAD_HALF_WIDTH_MM: i64 = 2_000`

Presentation must reuse this constant; it must not define a second width value.

A cell is zoneable if and only if both conditions hold against the current `RoadNetwork`:

1. For **every** road centreline segment, the minimum Euclidean distance from that finite
   segment to the cell's closed square is **strictly greater than 2,000 mm**.
2. The cell centre is at a distance **less than or equal to 24,000 mm** from at least one
   finite road centreline segment.

The first condition is a clearance test against the entire square, not only its centre or
corners. The second is a frontage/reach test against at least one road. With no road segments,
no cell is zoneable. Equality at 2,000 mm fails condition 1; equality at 24,000 mm passes
condition 2.

All comparisons use exact integer geometry and `i128` intermediates; no `f32`, `f64`,
square roots, epsilon, or floating-point geometry may influence eligibility. Squared-distance
comparisons are used. Segment endpoints are included because roads are finite segments, not
infinite lines.

`can_zone(cell)` is a public read-only query over the current road network. It must not mutate
state or caches in a way that changes authoritative behavior.

## 4. Zone state and commands

A zone category is one of:
- `Residential`
- `Commercial`
- `Industrial`

Density is one of:
- `Low`
- `High`

The command boundary is:

- `SetZone { id, from, to, category, density }`
- `ClearZone { id, from, to }`

The rectangle includes both endpoint cells. Normalize the two corners independently on x and z
before enumerating cells. The rectangle must contain at most **1,024 cells**. If its inclusive
width × height exceeds that limit, return `TooLarge` without changing any state. Compute the
area with checked or widened arithmetic before enumeration so malicious/extreme coordinates
cannot overflow.

Every consumed command emits exactly one `ZoneCommandResult` carrying the same command ID.
Outcome cell lists are sorted in ascending `CellId` order.

### 4.1 SetZone

- Ignore cells outside the valid whole-cell map bounds.
- Ignore cells that are not currently zoneable.
- Change only cells whose stored zone is absent or differs in category/density.
- If a cell changes to a different zone, remove its existing building and its pending lifecycle
  event before storing the new zone.
- If at least one cell changes, return the changed cells in sorted order.
- If no cell changes, return `Err(ZoneCommandError::NoEligibleCells)`.
- A rejected command leaves all zone/building state and event queues unchanged.

### 4.2 ClearZone

- Clear zone and building state for each cell in the rectangle, regardless of current road
  eligibility.
- Clearing a cell also removes its pending lifecycle event.
- Return all cells whose zone or building state actually changed, sorted by `CellId`.
- If nothing was present to clear, return `Err(ZoneCommandError::NothingToClear)`.
- A rejected command leaves all state unchanged.

Successful mutations return `Ok(ZoneCommandOutcome::Set { changed_cells })` or
`Ok(ZoneCommandOutcome::Cleared { changed_cells })`. No-op commands are errors:
`ZoneCommandError::NoEligibleCells` and `ZoneCommandError::NothingToClear`; an oversized
rectangle returns `ZoneCommandError::TooLarge`. Command correlation, one-result semantics, and
these result distinctions are part of the public contract.

## 5. Command ordering and pause

Within `SimulationSet::ApplyCommands`, execute in this exact order:

1. Apply queued road commands.
2. Reconcile zoning eligibility against any road-network revision changes.
3. Apply queued zone commands.

This order ensures that a zone command in the same fixed tick sees the resulting road network.
The complete `ApplyCommands` phase continues to run while paused. Pausing gates only
`SimulationSet::Advance`; it must not block road commands, zone commands, reconciliation, or
publication. `SimulationClock` and building lifecycle state do not advance while paused.

The existing road command correlation and atomicity contracts remain unchanged.

## 6. Incremental road-to-zoning synchronization

Do not scan the entire cell grid after every road edit. Keep a deterministic snapshot:

`SegmentId -> (start WorldPos, end WorldPos)`

When `RoadNetwork::revision()` is unchanged, reconciliation does no geometry work. When the
revision changes:

1. Build the current ordered segment snapshot.
2. Compare old and current snapshots by `SegmentId`, detecting added, removed, and geometry-
   changed segments.
3. For each changed segment, derive a conservative cell-index rectangle around both its old
   and new finite geometry. Expand each segment's axis-aligned bounds by 24,000 mm plus the
   cell half-size; this covers every cell whose centre could enter/leave the frontage radius and
   every square that could violate the 2,000 mm clearance. Clamp the resulting x range to valid
   cell bounds.
4. Do not enumerate unzoned cells. Keep zones in a `BTreeMap<CellId, Zone>`; for each candidate
   x value, use `BTreeMap::range` over that x interval and filter the returned entries by the
   candidate z interval. Union the matching already-zoned keys from old/new segment rectangles
   into a `BTreeSet<CellId>`. This makes candidate work proportional to existing zones in the
   affected x ranges, not to empty grid area.
5. Re-evaluate only those currently zoned candidate cells against the complete current road
   network. If a zoned cell is no longer zoneable, remove its zone and building state, cancel
   its pending lifecycle event, and publish `CellChanged(cell)`.
6. Replace the stored segment snapshot and revision only after reconciliation completes.

A newly added or changed segment may make previously unzoned cells eligible, but zoning is never
created automatically. Candidate cells without an existing zone do not gain a zone.

The algorithm may inspect all current road segments when evaluating each candidate cell; the
requirement is to avoid a full-map scan on each road revision, not to introduce a spatial index.
Use only `BTreeMap` and `BTreeSet` for authoritative ordered collections. No hash map, RNG, or
spatial index is permitted in M2.

## 7. Versioned building catalog

The canonical asset path is `assets/buildings/catalog.ron`. It has `version: 1` and contains
building entries with exactly these fields:

- `id`
- `category`
- `density`
- `level`
- `construction_ticks`
- `upgrade_after_ticks: Option<u64>`
- `capacity`

The shipped `assets/buildings/catalog.ron` defines Residential, Commercial, and Industrial
at Low and High density, each with levels 1 and 2. Suggested tuning values are 50 construction
ticks and 300 upgrade ticks. This is a constraint on the shipped asset, not a parser-wide
maximum: the parser accepts any non-empty, contiguous level sequence beginning at level 1.
Catalog entries are data, not hard-coded category/level branches in lifecycle systems.

The pure simulation API is:

`parse_catalog(&str) -> Result<BuildingCatalog, CatalogError>`

The simulation crate owns parsing and validation. The game crate embeds the asset with
`include_str!` so the same content is available on native and WebAssembly targets. Add only
`serde` with derive support and `ron` 0.12 as new simulation dependencies. Update
`ARCHITECTURE.md` to list these explicitly approved dependencies.

Reject a catalog if any of the following is true:

- The version is not exactly 1.
- Any unknown field is present (deny unknown fields at every schema level).
- Any building ID is duplicated.
- `construction_ticks == 0` or `capacity == 0`.
- A category/density pair does not have level 1.
- Levels for a category/density pair are not contiguous from level 1.
- A level has an `upgrade_after_ticks` value when no next level exists.
- A level has no `upgrade_after_ticks` value when a next level exists.

The parser does not require exactly two levels; it accepts contiguous levels 1..=N for each
category/density pair. The shipped catalog asset is separately required to contain exactly
levels 1 and 2 for every pair. Catalog ordering is deterministic; matching entries are sorted
by `id` before selection.

`BuildingCatalog` is a Bevy `Resource`. If the resource is absent, simulation must not start
or advance construction and must not panic; zoning and road simulation remain usable. The game
crate loads the embedded catalog in PR B. If parsing fails, game startup must stop with a clear,
actionable error message that identifies the catalog asset and parse/validation cause.

## 8. Building lifecycle

A building occupies exactly one zoned cell. It follows:

`Constructing(level) -> Occupied(level) -> Constructing(level + 1) -> Occupied`

Only `SimulationSet::Advance` progresses construction and upgrade timers. Pause freezes all
progress. A building is removed when its zone is cleared, its zone changes, or its cell becomes
invalid after a road revision.

Maintain a `BTreeSet<CellId>` of zoned cells that currently have no building. Update it on
zone creation/change/clear, building start/completion/destruction, and road reconciliation.
At the beginning of each simulation tick, start at most **four** new buildings by iterating this
set in ascending `CellId` order; do not scan every zone or the map each tick.

A missing `BuildingCatalog` resource means no building may start or progress; it is a safe
no-op, not a panic. For a cell, first select catalog entries matching its category, density,
and **level 1**, sorted by `id`. Only these level-1 entries are candidates for a new building.
Choose the index using:

`((x as i64).wrapping_mul(73_856_093) ^ (z as i64).wrapping_mul(19_349_663)).rem_euclid(n)`

where `n` is the number of matching level-1 entries. No RNG is used. If fewer than four
eligible cells exist, start only those available.

Do not decrement a remaining-ticks counter every tick. Store the absolute completion tick for
each construction/upgrade and keep pending work in:

`BTreeSet<(completion_tick, CellId)>`

At each `Advance`, process only events whose completion tick is due. On completion:
- `Constructing(level)` becomes `Occupied(level)`.
- If a next catalog level exists, schedule its upgrade at the occupied level's configured
  `upgrade_after_ticks` boundary. At that boundary, select the entry matching the same
  category and density at exactly `level + 1`, sorted by `id`, and use the same cell hash
  formula (with the matching-entry count for that level) to select the upgrade definition.
  Then transition to `Constructing(level + 1)`.
- `Constructing(level + 1)` completes to `Occupied(level + 1)`.
- The final level remains occupied and has no further scheduled upgrade.

The exact tick convention must be consistent: a construction started at tick T with
`construction_ticks = N` completes at tick T+N, not before. An upgrade configured for N ticks
after occupancy begins at the occupancy completion tick and becomes `Constructing(next_level)`
at that scheduled tick; the next construction duration is then measured from that transition.

When a building is destroyed or replaced before completion, remove its `(completion_tick, CellId)`
entry. A stale queue entry must never remain after the destructive operation. A cell has at most
one pending lifecycle event at a time. Use deterministic ordering for simultaneous completions.

Publish `CellChanged(CellId)` whenever a cell's zone changes, a building appears, disappears,
or changes lifecycle stage/level. Multiple causes in one fixed tick may be coalesced to one
notification per cell if the final authoritative state is already visible to readers; otherwise
publish each committed state transition in deterministic order. Presentation must reconcile from
authoritative state, not treat messages as the sole source of truth.

## 9. Performance and benchmark

Add `examples/zoning_bench.rs` to `bekratos-sim`. It must construct a representative network
and 10,000 zoned cells, then measure separately:

1. One short road edit and its incremental zoning reconciliation.
2. One 2 km road edit and its incremental zoning reconciliation.
3. One simulation tick, including due lifecycle events and the bounded start of up to four
   buildings.
4. One `SetZone` command over a 1,024-cell rectangle with 5,000 road segments in the network.
   The release-build target for this command is **under 5 ms**; report the measured result even if
   the target is not met.

Report the measured durations and workload counts in the PR description, including machine and
toolchain context. Do not add a spatial index unless the repository owner explicitly approves a
separate scope change. Benchmark measurements must be real and must not be fabricated or inferred
from test timings.

## 10. Required headless tests

### Grid and eligibility
- Negative coordinates use `div_euclid` correctly.
- Cells at the exact map bounds are valid only when the whole square is inside the bounds.
- Clearance boundary at 2,000 mm: equality is invalid and ±1 mm behaves correctly.
- Frontage boundary at 24,000 mm: equality is valid and ±1 mm behaves correctly.
- Diagonal finite-segment geometry and square-to-segment distance are covered.
- The independent test oracle implements its own geometry; it must not call or copy production
  zoning geometry helpers.

### Commands and road synchronization
- Rectangle corners are inclusive and a 1,024-cell rectangle is accepted.
- A 1,025-cell rectangle returns `TooLarge` and leaves state unchanged.
- Ineligible/out-of-bounds cells are skipped by `SetZone`; an all-no-op request returns
  `NoEligibleCells`.
- Changing a zone removes the old building and pending event.
- `ClearZone` removes zone/building/event state and reports only changed cells.
- Building a road over an existing zone clears the now-invalid zone and building.
- Removing a road updates frontage and clears zones that no longer qualify.
- For fixed-seed random road command sequences, incremental reconciliation produces exactly the
  same zoned-cell set as a fresh full recomputation using the independent test oracle.
- A 16 km-long road edit uses the indexed `BTreeMap::range` candidate discovery, visits only
  already-zoned candidates in its affected x/z bounds, and produces the same result as the
  independent full-recomputation oracle.

### Catalog and lifecycle
- The real RON asset parses successfully.
- Every catalog validation failure listed in Section 7 has a focused test.
- Construction and upgrade transitions occur on the exact configured ticks.
- Pause prevents lifecycle advancement.
- Destroying a constructing building removes its pending queue entry.
- Running the same command sequence twice yields identical complete simulation state and outcomes.

## 11. PR boundaries

### PR A — `feat/m2-zoning-sim`

Base: the accepted M1b `main` commit `ccbb0ddc5d82ab6d169ac72877013b3119ca2119`.

Contains only:
- M1b acceptance and M2 status/documentation updates.
- The canonical M2 design contract.
- `bekratos-sim` zoning/building domain model, commands, synchronization, catalog, lifecycle,
  tests, and benchmark.
- Approved dependency and lockfile updates.

No game-crate presentation, input, UI, mesh, or material work.

### PR B — `feat/m2-zoning-game`

Base: the PR A branch, not `main`.

Contains only:
- Read-only zone/building projection.
- Shared zone quad and one material per zone category.
- Shared building cube, level-based height, and shorter construction-stage appearance.
- Incremental entity updates driven only by `CellChanged`, plus a full rebuild from authoritative
  state.
- Zone tools, drag rectangle selection, valid/invalid preview, density toggle, pause/speed controls,
  HUD, and headless input tests.

PR B must not change authoritative simulation rules or add any out-of-scope gameplay.

## 12. PR validation contract

Each PR must pass:

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-targets --all-features
cargo build --locked -p bekratos-city --target wasm32-unknown-unknown --release
```

Mark the PR Ready only after the checks are green. Add the comment `@coderabbitai review`.
Do not merge either PR automatically. M2 must not be marked Done before the repository owner
accepts and merges the required work.
