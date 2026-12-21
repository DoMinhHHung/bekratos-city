# Roadmap

Bekratos City is planned as a simulation-first city builder inspired by the systemic depth and
creative freedom associated with Cities: Skylines 1 and Cities: Skylines 2. The roadmap is staged
so that simulation correctness and scalability precede visual breadth.

## Phase A — Reliable foundation

- Establish Rust/Bevy startup, toolchain, CI, audit, and repository standards.
- Define stable coordinate, map, time, command, event, and persistence contracts.
- Keep the application runnable on desktop and buildable for WebAssembly.

## Phase B — Buildable city

- Implement road geometry, graph connectivity, intersections, and editing tools.
- Add zoning, parcel rules, building placement, construction, and removal.
- Project simulation roads and buildings into meshes and interaction visuals.

## Phase C — A functioning city

- Add utilities and service coverage with explicit capacity and maintenance costs.
- Introduce citizens, households, activity demand, traffic, and public transport.
- Ensure fixed-tick determinism and bounded processing for large cities.

## Phase D — City management

- Implement taxation, budgets, operating costs, land value, demand, and policy systems.
- Provide information panels that explain city outcomes and bottlenecks.
- Move balancing values and content definitions into validated data assets.

## Phase E — Scale and ship

- Profile simulation and rendering separately; optimize measured bottlenecks.
- Add versioned persistence, content compatibility, and safe migration.
- Improve accessibility, usability, platform packaging, and WebAssembly delivery.

## Delivery policy

Roadmap phases are directional rather than calendar promises. Each milestone must define scope,
acceptance criteria, tests, and dependency decisions before implementation. Milestones move to
**Done** only after their criteria are met and CI passes on the merged revision.
