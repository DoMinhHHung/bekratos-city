# Road System — M1a (Headless Simulation)

**Design status:** Ready for implementation  
**Milestone:** M1a — Road Simulation (Headless)  
**Owner:** `bekratos-sim`  
**Scope restriction:** Simulation and headless tests only. No camera, rendering, meshes, mouse tool, or game-crate road state.

This document is the implementation contract for M1a. The milestone checklist lives in
[Milestones](../MILESTONES.md#m1a--road-simulation-headless), and the architectural ownership
rules live in [Architecture](../ARCHITECTURE.md#road-command-and-state-ownership).

## 1. Goals and non-goals

M1a establishes an authoritative, deterministic road network that can be edited through typed
commands without any Bevy window or rendering dependency.

Goals:

- Build and remove straight road segments.
- Reuse nearby road nodes through deterministic snapping.
- Split an existing segment when a new road terminates on it.
- Create a shared node and split the affected segments when roads cross.
- Validate edits before mutation through a Plan → Apply contract.
- Preserve complete network state when a command is rejected.
- Process road edits while paused without advancing simulation time.
- Prove behavior through headless unit and integration tests.

Not in M1a:

- Curves, arcs, bezier control points, ramps, bridges, tunnels, elevation changes, or terrain grading.
- Road mesh generation, materials, rendering, camera controls, or mouse input.
- Traffic, pathfinding, lane simulation, road cost/economy, zoning frontage, and road upgrade rules.
- A full road-profile/catalogue system. `RoadTypeId` is an opaque domain identifier carried by segments.
- Floating-point coordinates or floating-point intersection decisions.

M1a starts with straight, planar roads. The data model leaves room for additional
`RoadGeometry` variants later without requiring the M1a implementation to support them.

## 2. Coordinate contract

### 2.1 `WorldPos`

`WorldPos` is an authoritative simulation type defined in `bekratos-sim`, not in the game crate's
Core, UI, or Presentation modules.

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorldPos {
    /// East/west position in millimetres.
    pub x: i64,
    /// Height in millimetres.
    pub y: i64,
    /// North/south position in millimetres.
    pub z: i64,
}
```

Rules:

- All coordinates are signed integer millimetres (mm).
- `x` and `z` describe the horizontal road plane; `y` is height.
- M1 is strictly planar: **every accepted road position has `y == 0`**.
- The map bounds are inclusive: `-16_000_000 <= x <= 16_000_000` and
  `-16_000_000 <= z <= 16_000_000` (±16 km from the world origin).
- Both command input positions and every resulting snapped/intersection position must remain
  inside the map bounds.
- Convert to Bevy `f32` coordinates only in Presentation when building transforms or meshes.
  Never convert authoritative positions to floating point for snapping, topology, or validation.

```rust
pub const MAP_LIMIT_MM: i32 = 16_000_000;
pub const SNAP_RADIUS_MM: i32 = 4_000;
pub const MIN_SEGMENT_LENGTH_MM: u32 = 8_000;
pub const MAX_SPLITS_PER_COMMAND: u32 = 32;

// Descriptive aliases used throughout the design contract.
pub const ROAD_WORLD_BOUND_MM: i64 = MAP_LIMIT_MM as i64;
pub const ROAD_SNAP_DISTANCE_MM: i64 = SNAP_RADIUS_MM as i64;
pub const ROAD_MIN_SEGMENT_LENGTH_MM: i64 = MIN_SEGMENT_LENGTH_MM as i64;
pub const ROAD_MAX_SPLITS_PER_COMMAND: usize = MAX_SPLITS_PER_COMMAND as usize;
```

The minimum length is evaluated in the horizontal `x/z` plane. Since M1 requires `y == 0`, no
vertical-distance term is involved.

## 3. Stable identifiers

Identifiers are strongly typed and ordered so they can be used as deterministic keys. Their
numeric fields are private; callers receive IDs from simulation outcomes and may compare or store
them, but cannot manufacture arbitrary IDs through the public API.

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SegmentId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoadTypeId(u32);
```

- `NodeId` identifies one topological junction/end-point.
- `SegmentId` identifies one road edge between two nodes.
- `RoadTypeId` identifies the road type assigned to a segment. M1a treats it as an opaque,
  already-selected ID; the road catalogue and profile validation are outside this milestone.
- Node and segment IDs are monotonically allocated by `RoadNetwork`, are never reused, and are
  committed only when a plan is applied successfully.
- ID allocation order is deterministic. A rejected or stale plan must not consume IDs.

### 3.1 Deterministic split identity

A road segment stores its endpoint orientation from the command that created it. When an existing
segment is split, the original `SegmentId` remains on the first piece from its stored
`start_node` to the first split point. Additional pieces receive new IDs in that same stored
start-to-end order. Pieces created for a newly submitted road receive IDs in the command's
start-to-end order.

New nodes are allocated in a stable order: newly needed command endpoints first (start, then end),
followed by unique intersection/split positions ordered along the submitted road from start to end.
Existing segments are examined in ascending `SegmentId` order. An intersection shared by multiple
segments creates exactly one shared `NodeId`.

This preserves existing segment identity where possible and makes ID assignment reproducible.

## 4. Geometry, nodes, and segments

### 4.1 `RoadGeometry`

M1a supports only a straight segment. Its geometric endpoints are the positions of its referenced
`RoadNode` values; the geometry enum does not duplicate those coordinates.

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadGeometry {
    Straight,
}
```

Future curves must add an explicit geometry variant and their own deterministic representation.
They must not reinterpret `Straight` or introduce floating-point source data.

### 4.2 `RoadNode`

A node represents a shared endpoint or intersection. Its incident segment set is authoritative
topology and is kept in sorted order.

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadNode {
    id: NodeId,
    position: WorldPos,
    incident_segments: std::collections::BTreeSet<SegmentId>,
}
```

Expose read-only getters for the ID, position, and incident segment iterator/set. Do not expose
mutable access to its fields or adjacency set.

### 4.3 `RoadSegment`

A segment is an undirected road edge with a stable stored endpoint orientation. It references
nodes; it does not own independent endpoint coordinates.

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadSegment {
    id: SegmentId,
    start_node: NodeId,
    end_node: NodeId,
    road_type: RoadTypeId,
    geometry: RoadGeometry,
}
```

Expose read-only getters. Every segment must reference two distinct existing nodes. Both endpoint
nodes must list the segment in their incident-segment sets. The segment's geometry is `Straight`
for all M1a-created segments.

## 5. `RoadNetwork`

`RoadNetwork` is the only authoritative owner of road nodes, segments, adjacency, and ID
allocation. Its maps and allocator/revision state are private. No caller may mutate internal
collections directly.

```rust
use std::collections::{BTreeMap, BTreeSet};
use bevy_ecs::prelude::Resource;

#[derive(Debug, Clone, PartialEq, Eq, Default, Resource)]
pub struct RoadNetwork {
    nodes: BTreeMap<NodeId, RoadNode>,
    segments: BTreeMap<SegmentId, RoadSegment>,
    next_node_id: u64,
    next_segment_id: u64,
    revision: u64,
}
```

Required read-only API (exact naming may follow crate conventions, but the semantics are fixed):

```rust
impl RoadNetwork {
    pub fn node(&self, id: NodeId) -> Option<&RoadNode>;
    pub fn segment(&self, id: SegmentId) -> Option<&RoadSegment>;
    pub fn nodes(&self) -> impl Iterator<Item = &RoadNode>;
    pub fn segments(&self) -> impl Iterator<Item = &RoadSegment>;
    pub fn adjacency(&self) -> impl Iterator<Item = (NodeId, &BTreeSet<SegmentId>)>;
    pub fn revision(&self) -> u64;
}
```

The iterators follow `BTreeMap` key order. No mutable map/set getter is exposed. The private
`next_node_id`, `next_segment_id`, and `revision` are part of network identity/state for
atomicity and deterministic replay.

Invariants after every successful Apply:

1. Every segment endpoint references an existing node.
2. Each segment appears in both endpoint nodes' incident sets.
3. Each node's incident set contains only existing segments that reference that node.
4. No zero-length segment exists; every segment is at least 8 m long.
5. No pair of segments has a positive-length collinear overlap.
6. Every position is inside the map bounds and has `y == 0`.
7. IDs are unique, monotonic, and never reused.

Removing a segment removes it from both endpoint adjacency sets. Any endpoint node whose incident
set becomes empty is removed from `nodes`. Nodes that still connect to another segment remain.

## 6. Commands, outcomes, and errors

### 6.1 `RoadCommand`

Commands describe requested changes; they are not state mutations.

```rust
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadCommand {
    BuildStraight {
        start: WorldPos,
        end: WorldPos,
        road_type: RoadTypeId,
    },
    RemoveSegment {
        segment_id: SegmentId,
    },
}
```

M1a deliberately exposes only straight-road construction and segment removal. Later commands
(e.g. road upgrade or multi-segment drawing) require a separate design decision.

### 6.2 `RoadOutcome`

Only successfully applied commands publish outcomes. The outcome describes committed changes and
contains IDs, not renderer entities.

```rust
#[derive(Message, Debug, Clone, PartialEq, Eq, Default)]
pub struct RoadOutcome {
    pub created_nodes: Vec<NodeId>,
    pub created_segments: Vec<SegmentId>,
    /// Existing segment IDs whose geometry/topology was split or updated.
    pub updated_segments: Vec<SegmentId>,
    pub removed_segments: Vec<SegmentId>,
    pub removed_nodes: Vec<NodeId>,
}
```

Each vector is emitted in deterministic order. A rejected command publishes no success outcome;
its typed `RoadError` is returned to the command caller/dispatcher.

### 6.3 `RoadError`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadError {
    OutOfBounds,
    TooShort,
    Overlapping,
    TooManySplits,
    SegmentNotFound,
    InvalidIntersection,
    StalePlan,
}
```

- `OutOfBounds`: an input, snapped position, or resulting split/intersection position is outside
  the inclusive world bounds, or an M1 position has `y != 0`.
- `TooShort`: the requested road or any resulting piece would be shorter than 8 m.
- `Overlapping`: the proposed road has a positive-length collinear overlap with an existing
  segment.
- `TooManySplits`: the command would introduce more than 32 unique split points.
- `SegmentNotFound`: a removal command references no existing segment.
- `InvalidIntersection`: integer-mm quantization would make the resulting topology invalid
  (for example, a zero-length piece or an unresolvable collapsed intersection).
- `StalePlan`: the network revision changed between Plan and Apply.

No error path may partially mutate the network or consume IDs.

## 7. Plan → Apply

Planning and committing are distinct operations. Validation must finish before any authoritative
state changes.

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadPlan {
    // All fields are private. A plan can only be created by RoadNetwork::plan.
    base_revision: u64,
    node_upserts: Vec<RoadNode>,
    segment_upserts: Vec<RoadSegment>,
    removed_segments: Vec<SegmentId>,
    removed_nodes: Vec<NodeId>,
    next_node_id: u64,
    next_segment_id: u64,
    outcome: RoadOutcome,
}

impl RoadNetwork {
    pub fn plan(&self, command: RoadCommand) -> Result<RoadPlan, RoadError>;
    pub fn apply(&mut self, plan: RoadPlan) -> Result<RoadOutcome, RoadError>;
}
```

The signatures above describe the public contract; helper types may be private to the simulation
module.

### Plan

- Reads the current `RoadNetwork` without mutating it.
- Validates map bounds, planar height, snapping, minimum length, overlap, split count, and all
  resulting topology invariants.
- Computes every node/segment upsert and removal needed for the command.
- Computes proposed IDs using local allocator copies; it does not advance the network allocators.
- Captures the current `revision` in `base_revision`.
- Returns `Err(RoadError)` without changing any field if any validation fails.

### Apply

- First compares `plan.base_revision` with the current network revision. If they differ, return
  `StalePlan` and do not mutate anything.
- Applies the already-validated removals/upserts in deterministic ID order.
- Commits the plan's next-ID values and increments the network revision exactly once.
- Returns the committed `RoadOutcome`.
- Does not run new geometry decisions or validation that could fail halfway through mutation.

Because a plan contains a validated delta and a base revision, the commit step is atomic at the
domain level. A rejected command or stale plan leaves nodes, segments, adjacency, allocator values,
and revision identical to their pre-command values.

The simulation command dispatcher preserves FIFO order. It runs the same Plan → Apply path for
every command and publishes an outcome only after successful Apply.

## 8. Geometry and topology behavior

All geometry is evaluated in the horizontal `x/z` plane, with `y == 0`.

### 8.1 Endpoint snapping

For each submitted endpoint:

1. Reject the raw position if it is outside world bounds or has non-zero `y`.
2. Find existing nodes whose horizontal squared distance is at most
   `4_000 * 4_000` mm².
3. Select the closest candidate. If distances tie, choose the lowest `NodeId`.
4. Use that exact node position and ID. If no node is within 4 m, keep the submitted position and
   plan a new node.
5. If both endpoints resolve to the same node, or any resulting road piece is shorter than 8 m,
   reject with `TooShort`.

Distance comparisons use squared integer distances; no square root or floating-point epsilon is
used. Endpoint snapping is against existing nodes. An endpoint lying exactly on the interior of a
segment is handled as a segment split, not as a separate approximate segment snap.

### 8.2 T-junction and segment splitting

When a submitted endpoint lies exactly on the interior of an existing straight segment, it becomes
a split point on that segment. The old segment is replaced by two or more straight pieces that
share the split node. The new road attaches to that same node.

The original segment's ID remains on the first child piece from its stored start endpoint.
Additional child pieces receive new IDs in stored start-to-end order. All affected endpoint and
split-node adjacency sets are updated in the same plan.

### 8.3 Crossings

For every existing segment, test the submitted straight line against that segment in the x/z plane.
A proper interior/interior crossing creates one shared node at the intersection and splits both
segments. An intersection at one segment endpoint and the other segment's interior is a T-junction
and splits only the segment whose interior is hit. Coincident endpoints are merged into one node.

A point shared by multiple intersecting segments is represented by one node, and every resulting
segment references that node. Crossings are topological connections, not merely visual overpasses;
grade-separated roads are outside M1a.

### 8.4 Overlap and short-piece rejection

- Two collinear segments may meet at a single endpoint.
- Any positive-length collinear overlap is rejected as `Overlapping`; M1a does not silently merge
  duplicate/overlaid road length.
- The original requested road and every piece created by snapping or splitting must be at least
  8,000 mm long. Otherwise reject the entire command as `TooShort`.
- The 32-split limit counts unique split/intersection points introduced by one command. If the
  count would exceed 32, reject the entire command as `TooManySplits`.
- If intersection quantization collapses distinct geometry into invalid or zero-length topology,
  reject the entire command as `InvalidIntersection`.

All these conditions are checked during Plan, before any node, segment, allocator, or revision is
changed.

## 9. Deterministic integer intersection math

The authoritative model uses integer millimetres. Segment orientation and intersection calculations
must not use `f32` or `f64`.

Use `i128` for:

- Cross products/orientation tests.
- Intersection numerators and denominators.
- Rational parameter comparisons and sorting of split points.
- Squared distances and squared segment lengths.

A cross product in the x/z plane is:

```rust
fn cross_xz(a: WorldPos, b: WorldPos, c: WorldPos) -> i128 {
    let ab_x = i128::from(b.x) - i128::from(a.x);
    let ab_z = i128::from(b.z) - i128::from(a.z);
    let ac_x = i128::from(c.x) - i128::from(a.x);
    let ac_z = i128::from(c.z) - i128::from(a.z);

    ab_x * ac_z - ab_z * ac_x
}
```

For two non-parallel segments `A + t(B-A)` and `C + u(D-C)`, compute the denominator and
parameter numerators using `i128` cross products. Use sign-normalized rational comparisons to
decide whether `t` and `u` lie in the closed interval [0, 1]. Do not divide to floating point to
test bounds or order intersections.

An exact rational intersection may not fall on an integer millimetre. Quantize each horizontal
coordinate to the nearest millimetre, with exact half-millimetre ties rounded away from zero.
Normalize the denominator before rounding so negative segment directions produce the same result.
The resulting shared `WorldPos` has `y = 0`. Re-run bounds, minimum-piece-length, duplicate-node,
and topology validation after quantization.

Collinear cases are detected separately: a non-collinear parallel pair does not intersect; a
collinear single-point touch is a legal connection; a positive-length overlap is rejected.

All calculations are comfortably within `i128` for the specified ±16 km map bounds. Keep the
intermediate types as `i128` through all comparisons and quantization; narrow only after the
result is proven to fit the `WorldPos` `i64` range.

## 10. Pause behavior

Pausing freezes authoritative simulation advancement without stopping the fixed schedule that
services commands. The pause state belongs to `bekratos-sim`:

```rust
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimulationRunning {
    running: bool,
}

#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SimulationClock {
    tick: u64,
}
```

- `SimulationSet::Advance` is guarded by `SimulationRunning`; when false, its systems do not run.
- `SimulationSet::ApplyCommands` and `SimulationSet::Publish` remain enabled while paused.
- The simulation-owned `SimulationClock` advances only inside `Advance`, so its tick count does
  not change while paused.
- **Do not call `Time<Virtual>::pause()` to pause the simulation.** Bevy's `FixedUpdate` follows
  virtual time; pausing that clock stops the entire fixed schedule and would prevent command
  handling. Keep virtual time unpaused and use `SimulationRunning` for the pause gate.
- Speed controls continue to use `Time<Virtual>::set_relative_speed(2.0)` or
  `set_relative_speed(3.0)`. Relative speed changes the fixed tick frequency while preserving
  the command pipeline.
- No render-frame timing, wall-clock delta, or entity spawn order may affect authoritative state.

PR1 registers the road message buffers but deliberately adds no command consumer. A later PR adds
the FIFO command-processing system to `ApplyCommands`; that system must remain active while
paused.

Headless tests verify that `Advance` and `SimulationClock` stop while paused, while the command
and publish phases remain serviceable.

## 11. M1a measurable acceptance criteria

All criteria below are required before M1a can be marked Done:

1. A three-arm junction produces exactly **4 nodes and 3 segments**.
2. A four-way crossing produces exactly **5 nodes and 4 segments**.
3. The same initial network plus the same ordered command sequence produces identical nodes,
   segments, stable IDs, adjacency, and outcomes.
4. A rejected command leaves the entire `RoadNetwork` unchanged, including node/segment maps,
   adjacency sets, next-ID allocators, and revision.
5. A valid road build command can be applied while paused, without advancing the simulation clock.
6. Removing a segment deletes each endpoint node that becomes isolated and preserves endpoint nodes
   that still have incident segments.
7. Minimum length, bounds, positive-length overlap, snap ties, split limit, and integer intersection
   edge cases have headless tests.
8. Tests require no window, renderer, camera, or Presentation plugin.

## 12. Implementation PR sequence

Keep M1a implementation in three focused PRs. Each PR must target the current integration branch
and include only its stated simulation scope plus tests/docs needed for that scope.

### PR1 — Types + pause command boundary

- Add `WorldPos`, strongly typed IDs, `RoadGeometry::Straight`, `RoadNode`, `RoadSegment`,
  `RoadNetwork`, `RoadCommand`, `RoadOutcome`, and `RoadError` in `bekratos-sim`.
- Keep `RoadNetwork` collections, adjacency, and allocators private; expose read-only getters.
- Register the `RoadCommand` and `RoadOutcome` message buffers. Do not add a command reader,
  dispatcher, planner, or applier in this PR.
- Add simulation-owned `SimulationRunning` and `SimulationClock` resources. Gate only
  `SimulationSet::Advance`; keep the fixed schedule and command boundary active while paused.
- Preserve 2x/3x speed through `Time<Virtual>::set_relative_speed`; do not pause virtual time.
- Add headless tests for type/network invariants, empty network access, message registration, and
  pause phase gating. No road build/remove behavior or visual behavior is included yet.

### PR2 — Straight build and remove

- Implement deterministic straight segment construction and removal.
- Implement endpoint-to-node snapping, map bounds, 8 m minimum length, and overlap rejection.
- Implement the complete Plan → Apply atomicity contract.
- Remove isolated endpoint nodes when a segment is deleted.
- Add headless tests for endpoints, connected roads, removal cleanup, bounds, minimum length,
  overlap rejection, ID stability, and unchanged state on rejected commands.

### PR3 — Split and crossing

- Implement endpoint-on-segment splitting and proper segment crossings.
- Implement shared intersection nodes, stable split identity, and deterministic segment/node ID
  allocation for split operations.
- Implement the 32-split command limit and `i128` intersection math/quantization.
- Add headless T-junction and four-way-crossing tests, plus collinear, endpoint-touch,
  near-boundary, quantization, short-piece, and determinism regression cases.
- Run the complete M1a acceptance suite. M1a is Done only when all criteria in Section 11 pass.

**M1b must not begin before PR1, PR2, and PR3 are merged and M1a is explicitly accepted.**
