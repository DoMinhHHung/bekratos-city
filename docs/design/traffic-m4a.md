# Traffic and Employment Simulation — M4a

## Status and boundary

M4a delivers employment allocation and derived road traffic in two layers:

- `bekratos-sim` owns authoritative employment/traffic results, deterministic routing,
  bounded incremental work, and atomic publication.
- The game crate reads published results and owns only the visual overlay and HUD.
  Presentation never mutates simulation state.

M4a does not implement individual citizen agents, households, schedules, public
transport, vehicle agents, road construction, economic feedback, or persistence.
No dependency is added.

## Employment supply and demand

- Each unit of `capacity` in a residential building whose stage is `Occupied`
  contributes one worker.
- Each unit of `capacity` in a commercial or industrial building whose stage is
  `Occupied` contributes one job.
- Other zone categories and non-Occupied buildings contribute neither workers nor jobs.
- Employment is allocated independently inside each connected road component.
  Residential and job cells without valid M3 road access are excluded.
- Reuse the M3 road-access query and component identity. M4a must not introduce a
  second frontage/access definition.

## Deterministic job assignment

Process residential buildings in ascending `CellId` order within a component. For
each home, assign workers to job capacity in ascending shortest-road-distance order;
break equal-distance job ties by ascending job `CellId`. A home may split its workers
across multiple job cells. Any workers left after all reachable job capacity is
exhausted are unemployed.

The allocator must avoid searches that cannot produce an assignment:

- If the component has no remaining job capacity, mark every remaining home unemployed
  immediately. Do not start or continue a route search for those homes.
- Stop expanding a home's nearest-job search as soon as enough remaining job capacity
  has been found to employ all workers in that home. The search must still settle all
  candidates at the boundary distance before choosing among equal-distance jobs, so
  the `CellId` tie-break is deterministic.
- Homes that resolve to the same M3 road-access endpoint share one search cache.
  Keep its settled-node/predecessor data, deterministic ordered job candidates, and
  frontier/cursor. A later home at that access endpoint consumes remaining capacity
  from the cache; if more candidates are needed, continue the existing frontier. Never
  restart the same access-point search from its origin.
- Search/cache identity includes the road revision and component generation. A road
  edit invalidates the affected cache. A building-stage/capacity edit changes job
  capacity inputs but does not require rebuilding road distances.

Assignments record employed and unemployed workers per residential cell and assigned
workers per job cell. Retain enough source/destination and predecessor information to
derive route flow deterministically without storing an independent full path copy for
every worker.

## Routes and segment flow

- An assignment uses a shortest path in the component's road graph.
- When equal-cost next segments are available, choose the smaller `SegmentId`.
- Each assigned worker contributes one unit to every segment on the chosen route.
- Segment flow is the sum of assigned workers whose route traverses that segment.
- Distances use the road system's integer millimetre edge lengths. No floating-point
  distance or tie-breaking is permitted.
- The independent test oracle reconstructs routes independently; it must not call or
  copy the production path-finding implementation.

## Capacity and congestion

Every segment has a traffic capacity of 200 workers per published assignment round.
Classify flow as:

- `Free`: flow below 100 (less than 50% capacity).
- `Busy`: flow from 100 up to, but not including, 180 (50% to less than 90%).
- `Congested`: flow of 180 or greater (90% capacity or greater).

Flow is not clamped to capacity. Congestion is descriptive and does not change
shortest-path costs or trigger capacity-constrained rerouting in M4a.

## Incremental calculation, publication, and invalidation

A calculation uses an immutable input snapshot for one connected road component.
At most 64 residential buildings may be processed per simulation tick, counted across
all components. Calculation advances only in `SimulationSet::Advance`; command
application and paused command handling do not spend traffic calculation budget.
A tick may finish one component and start another only while remaining within the same
64-home budget.

Intermediate results remain private. Publication replaces one component's complete
employment and traffic result atomically; consumers never see partially assigned homes
or partially accumulated segment flows.

### Building changes while a calculation is active

- A building stage or capacity change marks that component dirty.
- Keep the currently published result visible while the new calculation is pending or
  running. Do not clear it merely because a building changed.
- Finish the active immutable snapshot, publish its complete result, then enqueue a
  fresh calculation from the latest building inputs. Do not restart the active snapshot
  immediately; this preserves forward progress under repeated building changes.
- Coalesce changes per component. A component has at most one active calculation and
  one dirty-again marker.
- The new result replaces the previous published result only when the new snapshot is
  complete and still belongs to the current component generation.

### Road topology changes

- A road edit invalidates the road-access/search caches for affected old/new components.
- Remove the published results for affected components immediately, because their
  routes and segment identities no longer describe the current network.
- Cancel in-progress work for those affected component generations and enqueue
  calculations for the resulting current components.
- Preserve published and in-progress results for unrelated components.
- A building edit does not remove a published result; a road edit does.

### Determinism and convergence

For a fixed current road/building snapshot, once recalculation has converged, the
published result must equal a one-shot calculation from that same snapshot. This
history-independence guarantee applies to the converged result, not to the deliberately
retained previous publication during an in-progress building-only recalculation.
Ordering is deterministic by `CellId` for homes/jobs, `SegmentId` for path ties, and
stable component order.

## Work bounds and data structures

- The hard per-tick home budget is 64, including work across multiple components.
- Never perform a full road-network scan for each home. Build/reuse component adjacency
  once per road revision and search only within the relevant component.
- Never scan all city state once per individual home. Snapshot construction and dirty
  discovery happen once per relevant component/input change; home processing advances
  by a sorted cursor.
- Reuse search state for homes with the same access endpoint as specified above.
- Avoid unbounded per-home path copies when a predecessor tree or compact route
  representation is sufficient.
- Every operation that can scale with city size must have an explicit bound or be
  amortized to a component/revision change. If the 64-home budget still causes a
  simulation tick above the 10 ms benchmark target, reduce the home count per tick or
  make path-search expansion resumable across ticks; record the measured choice and
  retain deterministic output.

## Presentation contract

- Pressing `O` cycles the overlay in this order:
  `Off -> Utilities -> Services -> Traffic -> Off`.
- The Traffic overlay maps each segment's `Free`, `Busy`, or `Congested` state to
  one shared material per state. Do not allocate a unique material per segment.
- Update a segment's material only when its traffic class changes. When Traffic is
  disabled or another overlay is selected, restore the segment's normal road material.
- The HUD displays employed and unemployed worker totals using ASCII characters only.
- Presentation is a projection of current state: after a road split/removal, reconcile
  visuals by stable segment identity and do not leave stale material overrides behind.

## Validation

Headless simulation tests must cover:

- Incremental seeded random road/building command sequences converge to the same
  employment and flow as a separately implemented one-shot oracle.
- Total segment flow equals the sum of workers assigned whose independently
  reconstructed routes traverse each segment.
- No tick processes more than 64 homes; a component with more than 64 homes requires
  multiple ticks. Verify the counter across component boundaries.
- Paused simulation does not advance traffic calculation or its search frontier.
- A building stage/capacity change during calculation keeps the old publication visible,
  lets that immutable snapshot finish, and then converges to the latest oracle result.
- A road edit clears only affected published results immediately, cancels affected
  work/caches, and preserves unrelated component results.
- Equal-distance jobs and equal-cost route choices follow the `CellId`/`SegmentId`
  tie-breaks.
- A component with no road access creates no workers/jobs/routes.
- Exhausted job capacity marks later homes unemployed without starting path searches.
- Search stops once one home has enough job capacity; multiple homes at one access
  endpoint reuse and continue one cache rather than repeating a search from the origin.

Headless presentation tests must cover:

- Overlay cycling through Off, Utilities, Services, Traffic, and back to Off.
- Traffic material selection for all three classes and restoration of normal road
  materials when leaving Traffic.
- Traffic overlay remains correct when a road is split or removed while it is active;
  deleted segments leave no stale presentation state.

## Benchmark

`traffic_bench.rs` runs three release-mode scenarios over the same linear road layout:
exactly 5,000 connected road segments and exactly 5,000 occupied residential buildings.
Use `residential_low_1` (20 workers per home), so each scenario has exactly 100,000
workers. Every scenario must verify actual segment count, occupied-home count, total
worker capacity, and occupied/road-accessible job capacity before timing; fail the
process if any requested count or capacity is not reached.

1. **Surplus jobs, nearby:** 3,000 occupied low-density level-2 commercial/industrial
   buildings (40 jobs each; 120,000 total job capacity), distributed along the road
   chain near the homes.
2. **Surplus jobs, one end:** the same 3,000 occupied job buildings and 120,000 total
   job capacity, concentrated at one end of the road chain.
3. **Job shortage:** 250 occupied low-density level-2 commercial/industrial buildings
   (40 jobs each; 10,000 total job capacity, exactly 10% of the 100,000 workers),
   distributed along the road chain.

For each scenario report the longest measured traffic simulation tick and the elapsed
time from starting a stable-snapshot calculation until its complete publication. The
slowest traffic-calculation tick target is below 10 ms. Run enough repetitions to make
the reported maximum meaningful, and print the workload verification alongside the
timings. The benchmark must return a failure exit code if any setup invariant fails;
do not print a partial workload as a successful benchmark.
