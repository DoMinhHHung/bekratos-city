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

Implementation is staged in three ordered parts within one PR. Part 1 establishes the types,
command boundary, pause behavior, and invariant/test contract. Part 2 implements straight
build/remove and temporarily rejects topology intersections that Part 3 will handle by splitting.
Part 3 adds endpoint-to-segment snapping, segment splitting, and shared crossing nodes. The
ROAD_MAX_SPLITS_PER_COMMAND limit applies to Part 3 split planning, not to Part 2.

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
pub const ROAD_WORLD_BOUND_MM: i64 = 16_000_000;
pub const ROAD_SNAP_DISTANCE_MM: i64 = 4_000;
pub const ROAD_MIN_SEGMENT_LENGTH_MM: i64 = 8_000;
pub const ROAD_MAX_SPLITS_PER_COMMAND: usize = 32;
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

When one command splits existing segments and creates pieces for the submitted road, allocate
`SegmentId` values in two groups: first allocate all additional pieces of existing segments, in
ascending original `SegmentId` order and each segment's stored start-to-end order; then allocate all
pieces of the submitted road in command start-to-end order. The original ID remains on the first
piece of every existing segment. Every piece of an existing segment retains that segment's
`road_type`.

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

#[derive(Debug, Clone, PartialEq, Eq, Resource)]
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
atomicity and deterministic replay. The manual `Default` implementation creates an empty network
and initializes both ID allocators to **1**; node and segment IDs therefore start at 1.

Invariants after every successful Apply:

1. Every segment endpoint references an existing node.
2. Each segment appears in both endpoint nodes' incident sets.
3. Each node's incident set contains only existing segments that reference that node.
4. No zero-length segment exists; every segment is at least 8 m long.
5. No pair of segments has a positive-length collinear overlap.
6. Every position is inside the map bounds and has `y == 0`.
7. IDs are unique, monotonic, and never reused.
8. The only permitted intersection or touch between two segments is a shared endpoint node
   referenced by both segments. A geometric crossing, positive-length overlap, or touch anywhere
   else is invalid.
9. Every node must be strictly more than `ROAD_SNAP_DISTANCE_MM` (4 m) from every segment that
   does not reference that node. Distance is to the finite segment, including its endpoints, and
   is compared exactly with integer squared-distance predicates in `i128`. A point on the segment
   has distance zero. A node exactly on a new road is connected to it by splitting the new road;
   a node at a nonzero distance up to and including 4 m that is not connected makes the command
   invalid. This forbids an unconnected node from sitting within the 4 m clearance of a road.

   This is a node-to-non-incident-segment rule, not a separate minimum-distance rule for every
   pair of nodes. In particular, it does not prohibit the endpoint nodes of the same valid segment
   from being close based on any additional node-to-node test; segment minimum length remains
   governed by invariant 4.

Removing a segment removes it from both endpoint adjacency sets. Any endpoint node whose incident
set becomes empty is removed from `nodes`. Nodes that still connect to another segment remain.

## 6. Commands, outcomes, and errors

### 6.1 `RoadCommandId` and `RoadCommand`

Commands describe requested changes; they are not state mutations. Each command carries a
caller-assigned `RoadCommandId` so its response can be correlated independently of processing
order.

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoadCommandId(u64);

impl RoadCommandId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadCommand {
    BuildStraight {
        id: RoadCommandId,
        start: WorldPos,
        end: WorldPos,
        road_type: RoadTypeId,
    },
    RemoveSegment {
        id: RoadCommandId,
        segment_id: SegmentId,
    },
}

impl RoadCommand {
    pub const fn id(self) -> RoadCommandId {
        match self {
            Self::BuildStraight { id, .. } | Self::RemoveSegment { id, .. } => id,
        }
    }
}
```

The caller assigns IDs that are unique within the shared road-command stream while their results
may still be observed. Multiple producers sharing that stream must coordinate ID allocation to
avoid collisions. Match every response by `RoadCommandId`; never infer request/response pairing
from FIFO position or message order.

M1a deliberately exposes only straight-road construction and segment removal. Later commands
(e.g. road upgrade or multi-segment drawing) require a separate design decision.

### 6.2 `RoadOutcome`

`RoadOutcome` is a plain result payload, **not** a Bevy message. It describes state changes
committed by a successfully applied command and contains simulation IDs, never renderer entities.

```rust
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoadOutcome {
    pub created_nodes: Vec<NodeId>,
    pub created_segments: Vec<SegmentId>,
    /// Existing segment IDs whose geometry/topology was split or updated.
    pub updated_segments: Vec<SegmentId>,
    pub removed_segments: Vec<SegmentId>,
    pub removed_nodes: Vec<NodeId>,
}
```

Each vector is emitted in deterministic order. The payload is carried by the result message below.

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
- `TooShort`: the requested road or any resulting piece would be shorter than 8 m, or both
  endpoints resolve to the same node.
- `Overlapping`: the proposed road has a positive-length collinear overlap with an existing
  segment, or both final endpoints lie on the same existing segment.
- `TooManySplits`: the command would introduce more than 32 unique split points.
- `SegmentNotFound`: a removal command references no existing segment.
- `InvalidIntersection`: the final quantized network violates invariant 8 or 9, including a node
  that is not connected to a segment within or at the 4 m finite-segment clearance, or a
  quantized intersection that cannot be represented as valid shared topology.
- `StalePlan`: the network revision changed between Plan and Apply.

### 6.4 `RoadCommandResult`

Every consumed `RoadCommand` produces **exactly one** `RoadCommandResult` message carrying the
request's `command_id`. This ID is the only request/response correlation key. The result does not
repeat the command payload; callers that need it for diagnostics retain their original request.

```rust
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct RoadCommandResult {
    pub command_id: RoadCommandId,
    pub result: Result<RoadOutcome, RoadError>,
}
```

- `Ok(RoadOutcome)` is published only after the command has been successfully applied.
- `Err(RoadError)` reports the rejection reason. A rejected command must leave the entire
  `RoadNetwork` unchanged, including nodes, segments, adjacency, ID allocators, and revision.
- `RoadCommandResult` is the message; `RoadOutcome` is only its success payload.

## 7. Plan → Apply

Planning and committing are distinct operations. Validation must finish before any authoritative
state changes.

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadPlan {
    // All fields are private. A plan can only be created by RoadNetwork::plan.
    base_revision: u64,
    next_revision: u64,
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
    pub(crate) fn apply(&mut self, plan: RoadPlan) -> Result<RoadOutcome, RoadError>;
}
```

The signatures above describe the implementation contract; Part 1 defines the types only. `plan` is
public and read-only. `apply` is `pub(crate)`, so code outside `bekratos-sim` cannot obtain
`ResMut<RoadNetwork>` and mutate authoritative topology directly.

### Plan

- Reads the current `RoadNetwork` without mutating it.
- For `BuildStraight`, use this exact error precedence: (1) `OutOfBounds`; (2) resolve each
  endpoint, preferring a nearby node and otherwise the nearest eligible segment-body projection;
  (3) `TooShort` for the requested or resolved whole road; (4) `Overlapping`; (5) `TooManySplits`;
  (6) `TooShort` for any resulting piece; (7) `InvalidIntersection` after checking the complete
  quantized network against invariants 8 and 9. `SegmentNotFound` applies to removal commands.
- Part 2 validates node snaps but temporarily rejects segment-body proximity and topology
  intersections. Part 3 implements endpoint-to-body snapping/splitting, split counting after
  coordinate quantization, pass-through nodes, and validation of the complete resulting topology.
- Computes every node/segment upsert and removal needed for the command.
- Computes proposed IDs using local allocator copies; it does not advance the network allocators.
- Captures the current `revision` in `base_revision`.
- Returns `Err(RoadError)` without changing any field if any validation fails.

### Apply

- First compares `plan.base_revision` with the current network revision. If they differ, return
  `StalePlan` and do not mutate anything.
- Once the revision check passes, Apply has no remaining fallible validation or geometry work.
- Applies the already-validated removals/upserts in deterministic ID order.
- Commits the plan's next-ID values and its precomputed next revision, incrementing the network
  revision exactly once.
- Returns the committed `RoadOutcome`.
- Does not run new geometry decisions or validation that could fail halfway through mutation.

### Command result contract

The `SimulationSet::ApplyCommands` road command system processes commands sequentially and
publishes exactly one `RoadCommandResult` for every consumed command:

- Successful Plan + Apply produces
  `RoadCommandResult { command_id: command.id(), result: Ok(outcome) }`.
- A Plan or Apply error produces
  `RoadCommandResult { command_id: command.id(), result: Err(error) }`.
- An `Err` result leaves the whole `RoadNetwork` byte-for-byte equivalent at the domain level:
  nodes, segments, adjacency, allocators, and revision are unchanged.
- No success outcome is published separately from the command result.

The simulation command queue is FIFO for deterministic processing order only. FIFO position is not
used to correlate a response with a request; producers match results by `command_id`. Planning is
read-only and Apply commits only a validated, non-stale plan. Part 1 defines the types and message
boundary only; it does not add a dispatcher, planner, or applier.

## 8. Geometry and topology behavior

All geometry is evaluated in the horizontal `x/z` plane, with `y == 0`.

### 8.1 Endpoint resolution priority

Resolve each requested endpoint independently in this order:

1. **Bounds and height:** reject the input if either horizontal coordinate is outside the
   inclusive `±ROAD_WORLD_BOUND_MM` bounds or if `y != 0`.
2. **Existing nodes:** find nodes within `ROAD_SNAP_DISTANCE_MM` (4 m), using horizontal squared
   Euclidean distance. Choose the nearest node; on an exact tie choose the smallest `NodeId`.
   If any eligible node exists, this node snap takes priority over every segment-body candidate.
3. **Existing segment bodies:** only when no node is within 4 m, find eligible finite-segment
   interior projections within the 4 m perpendicular radius defined in Section 8.2. Choose the
   smallest exact squared perpendicular distance; on an exact tie choose the smallest
   `SegmentId`. Quantize the chosen projection using Section 9 and split that segment at the
   resulting point. A segment selected by this endpoint snap is excluded from this command's
   later proper-crossing pass.
4. **Free point:** if neither a node nor a segment body qualifies, retain the input integer-mm
   position as a new command endpoint.

Node and segment candidates are compared with integer `i128` arithmetic. No square root, `f32`,
`f64`, or floating-point epsilon is used. When two endpoint projections quantize to the same
coordinate, they refer to one split point and one shared node.

If both endpoints resolve to the same node, or the requested/resolved whole road is shorter than
`ROAD_MIN_SEGMENT_LENGTH_MM`, reject with `TooShort` before overlap validation. Bounds and height
checks precede all endpoint resolution.

### 8.2 Segment-body proximity and projection

For a candidate segment with horizontal endpoints `A` and `B`, let `D = B - A = (dx, dz)`,
`len² = dx² + dz²`, and `P` be a candidate endpoint. All intermediate calculations use `i128`.

- Compute `dot = (P - A) · D`. The segment-body projection is interior only when
  `0 < dot < len²`; projections at or beyond either endpoint are handled by endpoint-node
  snapping, which has higher priority.
- Compute `cross = dx * (P.z - A.z) - dz * (P.x - A.x)`.
- The endpoint is within the 4 m segment-body radius only when
  `cross² <= ROAD_SNAP_DISTANCE_MM² * len²`.
- Compare candidate perpendicular distances as exact rational values (`cross² / len²`); do not
  divide to floating point. Break equal-distance ties by the smallest `SegmentId`.
- Quantize the orthogonal projection to the nearest millimetre using the half-away-from-zero
  rule in Section 9, then split the selected segment at that quantized coordinate.
- A segment selected by either endpoint's body snap is excluded from that command's later
  proper-crossing detection pass. It is still subject to the complete final-network validation.

The segment-body snap radius is a perpendicular-projection test whose projection must be in the
open interior of the finite segment. Invariant 9 is a separate, stricter final-network test using
the distance from a node to the closest point on the entire finite segment; it includes endpoint
regions and uses the same inclusive 4 m rejection boundary.

### 8.3 Crossings and node pass-through

Part 3 creates topological connections rather than visual overpasses. All crossings are resolved
through a single shared node after integer-mm quantization:

- A proper interior/interior crossing splits the existing segment and the submitted road.
- A new endpoint snapped to an existing segment body splits that segment and is an endpoint of
  the submitted road.
- A T-junction splits the affected existing segment; the existing segment's original ID remains
  on its first stored-start-to-split piece.
- If the submitted road passes exactly through an existing node in its interior, split the
  submitted road at that existing node and reuse its `NodeId`. Every existing segment already
  incident to that node remains attached to the same node.
- If multiple existing segments meet at the same quantized point, create or reuse exactly one
  shared node for all pieces. Split points are deduplicated by their coordinates after rounding.
- A node whose position is at a nonzero distance no greater than 4 m from the finite submitted
  road, but is not connected to it, rejects the entire command with `InvalidIntersection`. Do
  not bend the submitted road or move an endpoint to attract it to that node.

Invariant 9 is checked against the complete final network. Consequently, a very acute junction
whose short adjacent piece leaves a non-incident node within 4 m is invalid, even if the crossing
itself is geometrically well-defined. Such a junction is rejected rather than automatically
bent or displaced.

All existing-segment candidates are examined in ascending `SegmentId` order. Candidate segment
discovery and candidate node discovery remain behind dedicated helpers so a later spatial index
can replace the linear scans without changing topology decisions. Part 3 must not add a spatial index.

After quantization, validate every changed/new segment against the complete resulting network,
including segments outside the original candidate bounding box. In particular, re-check all
segment-to-segment contacts for invariant 8 and all node-to-non-incident-segment distances for
invariant 9. If rounding creates a forbidden contact or clearance violation, reject the entire
command with `InvalidIntersection`.

### 8.4 Overlap and short-piece rejection

- Two collinear segments may meet at exactly one shared topological node; this is valid.
- Any positive-length collinear overlap is rejected as `Overlapping`; M1a does not silently merge
  duplicate or overlaid road length.
- If both resolved endpoints lie on the same existing segment, including that segment's two
  endpoint nodes or two distinct body projections, reject as `Overlapping`.
- The requested road and the resolved post-snap whole road must each be at least 8,000 mm long.
  Otherwise reject the entire command as `TooShort`.
- Count split points only after all candidate split coordinates have been rounded to integer
  millimetres. Deduplicate by the resulting `WorldPos` coordinates; coincident rounded points
  count exactly once, even if several crossings or pass-throughs produced them.
- Count proper crossings, endpoint-to-body snaps, and existing nodes passed through by the new
  road. More than `ROAD_MAX_SPLITS_PER_COMMAND` (32) unique points returns `TooManySplits`.
- After the split-count check, reject with `TooShort` if any resulting piece of the submitted
  road or any affected existing segment is shorter than 8,000 mm. This includes a split point
  that leaves a short piece near an existing segment endpoint.
- Only after all pieces pass minimum length, validate the complete final quantized network
  against invariants 8 and 9. Any violation returns `InvalidIntersection`.
- The exact `BuildStraight` error order is: `OutOfBounds` → endpoint resolution (node before
  segment body) → whole-road `TooShort` → `Overlapping` → `TooManySplits` → per-piece
  `TooShort` → final-network `InvalidIntersection`.

All conditions are checked during Plan, before any node, segment, allocator, or revision changes.

## 9. Deterministic integer intersection math

The authoritative model uses integer millimetres. Segment orientation and intersection calculations
must not use `f32` or `f64`. Part 2 uses integer `i128` orientation, segment-intersection, and
squared-distance predicates to detect and reject invalid topology; it does not create or quantize
interior intersection points. Part 3 uses rational `i128` intersection calculations and the
quantization rules below when it creates split nodes.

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

An exact rational intersection or orthogonal endpoint projection may not fall on an integer
millimetre. Quantize each horizontal coordinate to the nearest millimetre, with exact
half-millimetre ties rounded away from zero. Normalize the denominator before rounding so
negative segment directions and reversed segment endpoint order produce the same coordinate.
The resulting shared `WorldPos` has `y = 0`.

For one command, merge split points by their quantized `(x, z)` coordinate, not by their exact
rational source. This deduplication happens before applying the 32-point limit. After quantization,
re-run whole-road and per-piece minimum length checks, then validate every changed/new segment and
every node against the complete resulting network for invariants 8 and 9. Rounding-created
invalid topology returns `InvalidIntersection` and leaves all network state unchanged.

When a segment is split, every resulting piece retains the `road_type` of the original segment.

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
- The `advance_simulation_clock` system runs after `SimulationSet::ApplyCommands` and before
  `SimulationSet::Advance`, and runs only when `SimulationRunning == true`.
- Systems assigned to `SimulationSet::Advance` observe the tick already incremented for that
  fixed frame. When paused, neither `Advance` nor the clock-update system runs; command handling
  and publication remain available.
- **Do not call `Time<Virtual>::pause()` to pause the simulation.** Bevy's `FixedUpdate` follows
  virtual time; pausing that clock stops the entire fixed schedule and would prevent command
  handling. Keep virtual time unpaused and use `SimulationRunning` for the pause gate.
- Speed controls continue to use `Time<Virtual>::set_relative_speed(2.0)` or
  `set_relative_speed(3.0)`. Relative speed changes the fixed tick frequency while preserving
  the command pipeline.
- No render-frame timing, wall-clock delta, or entity spawn order may affect authoritative state.

Part 1 registers the road message buffers but deliberately adds no command consumer. Part 2 adds
the FIFO command-processing system to `ApplyCommands`; that system must remain active while
paused.

Headless tests verify that `Advance` and `SimulationClock` stop while paused, while the command
and publish phases remain serviceable.

## 11. M1a measurable acceptance criteria

All criteria below are required before M1a can be marked Done:

1. After Part 3, a three-arm junction produces exactly **4 nodes and 3 segments**.
2. After Part 3, a four-way crossing produces exactly **5 nodes and 4 segments**.
3. The same initial network plus the same ordered command sequence produces identical nodes,
   segments, stable IDs, adjacency, and outcomes.
4. Every consumed command produces exactly one `RoadCommandResult`; callers distinguish commands
   with identical payloads by `command_id`, not FIFO position. An `Err` result leaves the entire
   `RoadNetwork` unchanged, including node/segment maps, adjacency sets, next-ID allocators, and
   revision.
5. A valid road build command can be applied while paused, without advancing the simulation clock.
6. Removing a segment deletes each endpoint node that becomes isolated and preserves endpoint nodes
   that still have incident segments.
7. Part 2 covers minimum length, bounds, positive-length overlap, node-snap ties, rejection of
   intersections, and unchanged state on every rejected build. Part 3 adds split-limit and integer
   intersection/quantization edge cases, plus an independent 1–9 invariant oracle and seeded
   randomized build/remove sequences.
8. Part 3 projection regression: for an existing segment from `(0, 0)` to `(40_000, 39_999)` in
   the `(x, z)` plane, build separately from `(40_000, 0)` to each of `(20_003, 19_997)` and
   `(19_997, 20_003)`. Both cases snap the second endpoint to the segment body and produce exactly
   **4 nodes and 3 segments**.
9. Part 3 short-piece regression: when an endpoint snaps to the segment body at a point 5 m from an
   existing segment endpoint, the command returns `Err(RoadError::TooShort)` and leaves the whole
   `RoadNetwork` unchanged.
10. Tests require no window, renderer, camera, or Presentation plugin.

## 12. Implementation PR sequence

Keep M1a implementation in **one pull request** with three ordered implementation parts,
represented by separate, sequential commit groups on the same branch. Each part may contain the
commits needed for its scope, but Part 2 must build on Part 1 and Part 3 must build on Part 2.
Keep each part limited to its stated simulation scope plus tests/docs needed for that scope.

### Part 1 — Types + pause command boundary

- Add `WorldPos`, strongly typed IDs including `RoadCommandId`, `RoadGeometry::Straight`,
  `RoadNode`, `RoadSegment`, `RoadNetwork`, `RoadCommand`, `RoadOutcome`,
  `RoadCommandResult`, and `RoadError` in `bekratos-sim`.
- Keep `RoadNetwork` collections, adjacency, and allocators private; expose read-only getters.
- Register `RoadCommand` and `RoadCommandResult` message buffers. Correlate each result through
  `RoadCommandId`, never FIFO position. `RoadOutcome` is a plain payload, not a message. Do not
  add a command reader, dispatcher, planner, or applier in Part 1.
- Add simulation-owned `SimulationRunning` and `SimulationClock` resources. Gate only
  `SimulationSet::Advance` and the clock-update system; keep `ApplyCommands` and `Publish`
  active while paused.
- Preserve 2x/3x speed through `Time<Virtual>::set_relative_speed`; do not pause virtual time.
- Add headless tests for type/network invariants, empty network access, message registration, and
  pause phase gating. No road build/remove behavior or visual behavior is included yet.

### Part 2 — Straight build and remove

- Implement deterministic straight-segment construction and removal in bekratos-sim.
- Implement endpoint-to-node snapping, inclusive map bounds, y == 0, the 8 m minimum length,
  and deterministic snap ties.
- Reject positive-length collinear overlap, including a new segment whose two endpoints lie on
  the same existing segment; allow a single shared-node touch.
- Temporarily reject proper crossings, T-junctions, new segments passing through existing nodes,
  and endpoints within 4 m of a segment body that did not snap to a node, all as
  InvalidIntersection. Part 2 does not split or snap to segment bodies.
- Implement the complete Plan -> Apply atomicity contract. RoadNetwork::plan is public and
  read-only; RoadNetwork::apply is pub(crate), checks the revision first, and has no fallible
  work after that check succeeds.
- Process each command sequentially in SimulationSet::ApplyCommands: plan against the current
  network, apply immediately, and emit exactly one result with the matching command_id.
- Keep command processing active while paused; do not advance SimulationClock while paused.
- Remove isolated endpoint nodes and preserve nodes still used by other segments. IDs are monotonic
  and never reused.
- Use i128 geometry predicates and early bounding-box rejection. Keep candidate-segment discovery
  behind one helper; do not add a spatial index in Part 2.
- Add headless tests for basic build, node reuse, rejected-state immutability, all overlap cases,
  intersections, removal cleanup, FIFO state visibility within a tick, controlled-time app updates,
  boundary/snap/tie behavior, command-ID correlation, determinism, and pause behavior.

### Part 3 — Split and crossing

- Implement endpoint-to-node and endpoint-to-segment resolution using the deterministic priority
  and projection rules in Sections 8.1–8.2.
- Replace Part 2's temporary `InvalidIntersection` rejections with endpoint-on-segment splitting,
  proper crossing splits, and existing-node pass-through splits.
- Implement shared intersection nodes, stable split identity, and deterministic segment/node ID
  allocation for all split operations, including the two-group `SegmentId` order in Section 3.1.
- Preserve each original segment's `road_type` on every resulting piece. Deduplicate split points
  by coordinates after rounding before counting them toward the 32-point limit.
- Enforce invariants 1–9, including finite node-to-non-incident-segment clearance, on the complete
  final network. Reject a non-connecting node within or at 4 m with `InvalidIntersection`.
- Implement the rational `i128` intersection math and half-away-from-zero millimetre quantization
  for intersections and endpoint projections.
- Add the independent invariant oracle (which must not call `road/geometry.rs` or `road/plan.rs`),
  fixed-seed xorshift build/remove sequences, and the specified dead-end order regression.
- Add headless T-junction and four-way-crossing tests, plus collinear, endpoint-touch,
  near-boundary, negative-coordinate, reversed-segment, half-millimetre, short-piece, split-limit,
  node-clearance, and determinism regression cases.
- Add both projection regression scenarios from Section 11 and run the complete M1a acceptance
  suite. M1a is Done only when all criteria in Section 11 pass.

**M1b must not begin before the single M1a implementation PR containing Parts 1, 2, and 3 is merged and M1a is explicitly accepted.**
