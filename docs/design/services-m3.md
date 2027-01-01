# Services and Facilities — M3

## Status and scope

M3 adds road-connected facilities, utility allocation, and public-service coverage in the headless bekratos-sim domain. No pipes/cables, citizen agents, demand simulation, or presentation code is included.

## Road access

A cell's access segment is the finite horizontal segment nearest to the cell center within an inclusive 24,000 mm radius. Use exact integer comparisons: compare squared point distance at endpoints and exact rational squared perpendicular distance for an interior projection. Ties choose the smallest SegmentId.

Segment length is floor(sqrt(dx² + dz²)) millimetres. Offset is the dot-product projection from the stored start node, clamped to [0, len], with integer division (floor). Segment orientation is the stored start-to-end orientation; travel is undirected. A building/facility without access is disconnected.

## Connected networks and path distance

Each connected component of the road graph is one utility/service network, identified for a snapshot by its smallest NodeId. Membership is derived from current topology and is not stable across edits.

Within a component, use Dijkstra with BTreeSet<(u64, NodeId)> as the frontier and integer segment lengths as weights. For two access points on the same segment, consider direct abs(offset1-offset2). Also consider routes through either endpoint; for different segments consider all endpoint combinations plus partial-segment offsets. Unreachable points have no distance. Use checked/saturating additions.

## Facility commands

The public contract is FacilityCommand::Place { id, cell, definition_id } and FacilityCommand::Remove { id, cell }. Each command emits exactly one correlated result. Rejected commands leave all authoritative facility state unchanged.

Placement requires an in-bounds cell satisfying the same geometry predicate as zoneable, not currently zoned, not already occupied by a facility, and a known definition_id. A road edit that makes a facility cell no longer zoneable removes that facility. SetZone ignores cells occupied by facilities; it neither overwrites nor removes them. Removal is explicit.

## Catalog

assets/services/facilities.ron is version 1, strict unknown-field rejection, and uses existing serde/ron only. It contains facility definitions and a demand table keyed by category/density/level. Definitions have stable IDs, kind, output/capacity, and range_mm for public services. Validate version, non-empty entries, unique IDs, positive capacities/outputs, positive service ranges, valid references, and complete demand rows for every building definition.

Kinds: utilities electricity, water, sewage, waste; public services police, fire, health, education. Utility definitions expose supply capacity. Service definitions expose capacity and range_mm. Demand is a non-negative integer per occupied building.

## Utility allocation

For each utility and connected component, supply is the sum of capacities of matching facilities; demand is the sum for Occupied buildings. Process buildings in ascending CellId and allocate min(remaining supply, demand) until supply is exhausted. A building is utility-satisfied only when all four utility demands are fully met. Missing access or missing suppliers means zero allocation.

## Public services

Police, fire, health, education are allocated independently. Candidate building/provider pairs must be in the same road component and within the provider's inclusive range_mm. Sort by (distance_mm, CellId); consume each provider's capacity in that order. Each building is served by at most one provider per service kind. Service coverage has no gameplay effect in M3.

## Building upgrade gate

At an occupied building's scheduled upgrade tick, start the upgrade only if all four utilities are fully satisfied. Otherwise reschedule the attempt exactly 100 simulation ticks later. Construction completion is not gated. Public services do not affect upgrades.

## Incremental recomputation

Recompute only when road topology/revision, facility state, or building stage changes. Coalesce changes and run at most once per fixed tick. Recompute only affected connected components; expose a read-only counter of components actually recomputed. An unchanged tick performs no component traversal or full-state scan.

The service system runs once in `SimulationSet::ApplyCommands`, after facility command processing and result/message publication. It therefore applies facility placement/removal while paused; the `Advance` phase is not required. Building-stage `CellChanged` events emitted during `Advance` are consumed on the next fixed tick.

Cache a road-access candidate index by road revision. When segments are added, removed, or changed, refresh access only for active cells in each changed segment's bounding box expanded by 24,000 mm; preserve cached access for all other cells. Rebuild the connected-component map from the cached access points, and dirty the old and new components touched by the edit. Build road adjacency once per road revision. Cache bounded Dijkstra maps per facility cell and range. A road edit invalidates only provider maps whose cells are detached or belong to an affected old/new component; route maps in disconnected, unchanged components remain valid. A facility-cell change invalidates that cell's map. Building-stage changes reallocate only their connected component and reuse provider route maps.

Batch changes and reuse per-component graph/access data. Do not scan all state once per changed cell/facility. Road edits can merge/split components; invalidation must include old and new memberships. If local invalidation cannot be proven for a road revision, full recomputation is acceptable but counted; facility/building changes remain local. A fixed tick coalesces all dirty component IDs in an ordered set and recomputes each component at most once.

## Required validation

- Insufficient supply and deterministic partial allocation.
- Two disconnected components do not share supply or services.
- Connector addition merges networks; removal splits them.
- A localized road change recomputes only the touched component(s), leaving unrelated components untouched.
- Indexed road access matches the exact full-segment-scan result for the same cells.
- Inclusive range boundary and equal-distance provider tie-breaking.
- Rejected commands preserve state and emit exactly one result.
- Identical command sequences produce identical state/allocation.
- Independent integer shortest-path oracle (Floyd-Warshall on small graphs) against seeded random graphs.
- Recompute counter proves unchanged ticks do zero work and local changes leave unrelated components untouched.

## Benchmark

cargo run --locked -p bekratos-sim --example services_bench --release builds 5,000 road segments, 5,000 occupied buildings, and 100 facilities. Measure one localized change (target <10 ms) and one unchanged tick (target <0.1 ms). Record OS, architecture, rustc, and raw timings in the PR description. Do not claim targets without executing the example.

## Non-goals

No pipes/cables, physical flow, citizen agents, demand simulation, service effects on gameplay, new dependencies, or render/UI code in bekratos-sim.
