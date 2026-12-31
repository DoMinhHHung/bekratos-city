# M3 Presentation: Facility Placement and Service Overlays

## Scope

This change is a game-layer presentation and input adapter for the M3 simulation contract. It must not add simulation rules, mutate simulation resources directly, or add a new simulation crate. All state changes go through `FacilityCommand`; the simulation remains authoritative.

Included:
- Load and validate `assets/services/facilities.ron` at game startup.
- Place and remove facilities through correlated commands.
- Read-only facility placement preview and last-command feedback.
- Cycle facility types while the placement tool is active.
- Cycle a single service overlay through Off, Utilities, and Public Services.
- Reuse mesh/material assets; never allocate one material per facility/building.
- Prevent a pointer over HUD/UI from producing world commands.

Excluded:
- New facility kinds or M3 allocation behavior.
- New service range/demand/road access rules.
- Overlay animation, heatmaps, traffic, zoning changes, or building lifecycle changes.
- Any change to the M3 headless simulation contract.

## Startup contract

The application loads the building catalog and facility catalog before plugins start. It calls `FacilityCatalog::validate_for_buildings` against the loaded `BuildingCatalog`; parse or coverage errors fail startup with the asset path and validation error. The same validated resources are inserted into the app and consumed by the simulation/presentation layers.

## Input contract

- `7`: switch to facility placement.
- `Tab`: advance to the next definition in the catalog's deterministic ID order while facility placement is active.
- Left click in the world: send `FacilityCommand::Place` with a new `FacilityCommandId`.
- `8`: switch to facility removal; left click sends `FacilityCommand::Remove` for the facility at the cursor cell.
- Existing road/zoning shortcuts and behaviors remain unchanged.
- Right click/Escape cancel the current preview/action.
- World commands are never emitted while the pointer is over a UI node or no valid world cursor exists.
- UI controls that participate in the HUD must carry the same pointer-hover exclusion contract as the existing HUD root.

The tool displays selected facility ID, preview validity, and latest correlated command result. Preview checks only deterministic presentation expectations (world bounds, zone/building/facility occupancy, and road eligibility); the simulation still revalidates every command.

## Overlay contract

A single overlay mode resource cycles in this order:
1. Off
2. Utilities — show occupied cells with full utility supply differently from partial/unsupplied cells.
3. Public Services — show occupied cells with at least one public service differently from cells with none.

The overlay is a read-only projection of `BuildingState`, `FacilityState`, and `ServiceState`. It does not change service state. One shared plane mesh and a bounded set of shared materials are created once. Entities are reconciled only when the selected mode or relevant simulation state changes; no mesh/material is allocated per cell.

## Determinism and correctness

- Facility definitions are enumerated from the catalog's ordered ID map; Tab cycling is stable.
- Command IDs are monotonic within the existing tool input resource and results are correlated by ID.
- UI pointer exclusion applies to road, zone, and facility interactions.
- Overlay entity membership is deterministic by `CellId` ordering and must match a full rebuild.
- Presentation systems never write `FacilityState`, `BuildingState`, or `ServiceState`.

## Validation

- Unit tests for catalog ID cycling, facility place/remove command emission, invalid cursor/HUD exclusion, preview cache invalidation, and overlay mode cycling.
- Projection tests compare incremental overlay entity sets with a full rebuild.
- Existing workspace tests, Format/Clippy, Windows, macOS, WASM, MSRV, and dependency audit remain required.
- Manual review checklist: select/place each facility family; reject invalid/occupied cells; remove facilities; use Tab to cycle definitions; check preview feedback; cycle all overlays; verify HUD clicks never send commands.
