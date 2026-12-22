# Milestones

Milestone status is one of:

- **Preparing:** scoped and designed; implementation has not started.
- **In Progress:** actively being implemented or reviewed.
- **Done:** acceptance criteria are met and required CI checks pass on the merged revision.
- **Blocked:** progress is stopped by an unresolved dependency or decision, which must be recorded.

## Milestone 0 — Foundation

**Status: In Progress**

Establish a reproducible repository and the architectural boundaries for the game.

Scope:
- Rust library and desktop binary, pinned toolchain, Bevy application bootstrap, a titled desktop window, and a primary 3D camera.
- Core, simulation, presentation, and UI plugin composition.
- Source, assets, and documentation layout, plus a headless integration smoke test for Core and Simulation plugin startup.
- Cross-platform CI, MSRV verification, WASM compilation, and dependency audit.
- Repository usage, development standards, and roadmap documentation.

Acceptance criteria:
- Formatting and Clippy with warnings denied pass.
- Locked workspace checks and tests pass on CI.
- Rust 1.97.1 MSRV check passes.
- WASM target compiles with the committed lockfile (browser execution/packaging is not part of M0).
- CI audit completes without unreviewed advisories.
- No gameplay feature is included in this milestone.

## Milestone 1 — Road System

**Status: Preparing**

Establish authoritative road data and editing behavior.

Scope:
- Confirm the provisional simulation tick rate and define game pause/speed controls in `core/time.rs` before implementing roads. The `bekratos-sim` plugin already owns the fixed-tick schedule and ordered phases.
- Coordinate and geometry representation with documented precision and bounds.
- Road classes/profiles, stable segment identity, connectivity, and intersection topology.
- Road placement/removal commands, validation, costs, and atomic application.
- Deterministic road graph updates and typed outcome events.
- Road mesh generation as a presentation-only projection.

Acceptance criteria:
- Geometry and topology invariants have focused unit tests.
- Invalid edits leave simulation state unchanged.
- Road graph updates are deterministic and bounded.
- Presentation can rebuild road meshes from simulation state.

## Milestone 2 — Zoning and Buildings

**Status: Preparing**

Connect zoning decisions to parcel/frontage rules and the building lifecycle.

Scope:
- Zone categories and density/land-use policies.
- Building definitions loaded from versioned data assets.
- Placement, construction, occupancy, upgrade, and removal lifecycle.
- Explicit interactions with roads and land ownership/frontage.

Acceptance criteria:
- Asset validation rejects malformed or incompatible definitions.
- Building transitions are deterministic and tested.
- Zoning and building state remain independent from mesh/entity lifetime.

## Milestone 3 — Utilities and Public Services

**Status: Preparing**

Model city infrastructure networks and service coverage.

Scope:
- Electricity, water, sewage, waste, and capacity/coverage calculations.
- Police, fire, health, education, and emergency service systems.
- Service and utility definitions in data assets.
- Bounded network updates and clear service outcome events.

Acceptance criteria:
- Coverage and capacity rules have deterministic tests.
- Network changes invalidate only affected areas.
- Service state is queryable without reading presentation entities.

## Milestone 4 — Citizens, Traffic, and Transport

**Status: Preparing**

Introduce population simulation and movement at city scale.

Scope:
- Households, citizen lifecycle, needs, and activity demand.
- Traffic demand, routing, congestion, and network capacity.
- Public transport lines, schedules, stops, and passenger movement.
- Simulation workload budgets and scalable spatial indexing.

Acceptance criteria:
- Citizen and traffic outcomes are independent of render FPS.
- Routing and movement have bounded work and regression tests.
- Visual representations can be recreated from authoritative state.

## Milestone 5 — Economy and City Management

**Status: Preparing**

Add the feedback loops that make city planning meaningful.

Scope:
- Taxes, income, operating costs, budgets, and debt policy.
- Land/building value, demand, and city-level indicators.
- Player policies and their impact on services, utilities, and population.
- Explicit economy events and explainable financial reports.

Acceptance criteria:
- Financial ledgers reconcile through deterministic tests.
- Every balance change has an identifiable simulation cause.
- Economy rules are data-driven where tuning is expected.

## Milestone 6 — Persistence, Content, and Release Readiness

**Status: Preparing**

Make cities portable and prepare distribution across supported platforms.

Scope:
- Versioned save/load format and migration strategy.
- Content validation, asset compatibility, and mod/content boundaries.
- Performance budgets, profiling, accessibility, and usability.
- Desktop packaging and WebAssembly delivery workflow.

Acceptance criteria:
- Save files round-trip and migrate from supported versions.
- Corrupt or incompatible saves fail safely without partial world mutation.
- Platform builds and release artifacts are reproducible.
