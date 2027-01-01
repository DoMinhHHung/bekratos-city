# Traffic and Employment Simulation — M4a

## Status and boundary

This document is the implementation contract for M4a simulation. It is a headless
`bekratos-sim` domain. It owns employment allocation, shortest-path assignment,
segment flow, congestion classification, and bounded incremental publication.
Presentation reads published results only.

M4a does not implement households, individual citizens, schedules, public transport,
vehicle agents, road construction, economic feedback, or persistence.

## Employment supply and demand

- Each unit of `capacity` in a residential building whose stage is `Occupied`
  contributes one worker.
- Each unit of `capacity` in a commercial or industrial building whose stage is
  `Occupied` contributes one job.
- Other zone categories and non-Occupied buildings contribute neither workers nor jobs.
- Employment is allocated independently inside each connected road component.
  Residential and job cells without M3 road access are excluded from allocation.
- The road-access query and component identity are reused from M3. No second road
  frontage or access definition is introduced.

## Deterministic job assignment

For each connected road component, residential buildings are processed in ascending
`CellId` order. For each home, assign as many remaining workers as possible to
the nearest job capacity by shortest road distance. If distances tie, choose the
smaller job `CellId`. A home may split its workers across multiple job cells.
When all reachable job capacity in that component is exhausted, remaining workers
are unemployed.

The assignment result records employed and unemployed workers per residential cell,
and assigned workers per job cell. Each assignment records enough source/destination
identity to derive route flow deterministically.

## Routes and segment flow

- A worker's route is a shortest path in the component's road graph.
- When equal-cost next segments are available, choose the smaller `SegmentId`.
- Each assigned worker contributes one unit to every segment on the chosen route.
- Segment flow is the sum of assigned workers whose route traverses that segment.
- The route oracle and production path finder must agree on integer millimetre edge
  lengths and deterministic tie-breaking. No floating-point distance is used.

## Capacity and congestion

Every segment has a traffic capacity of 200 workers per published assignment batch.
Classify the resulting flow as:
- `Free`: flow is below 100 (less than 50% capacity).
- `Busy`: flow is at least 100 and below 180 (50% to less than 90%).
- `Congested`: flow is at least 180 (90% capacity or greater).

Flow is not clamped to capacity. Congestion is a derived classification, not a
routing penalty; this milestone does not introduce capacity-constrained rerouting.

## Bounded incremental calculation and publication

A calculation operates on an immutable input snapshot for exactly one connected road
component. At most 64 residential buildings are processed per simulation tick.
Calculation advances only in `SimulationSet::Advance`; command application and
paused command handling must not spend traffic calculation budget. A tick may finish
a component and start/advance another only within the same 64-home total budget.

Intermediate work is private to the in-progress calculation. Published traffic state
is replaced atomically once, only after the component snapshot is fully processed.
Consumers never observe partial assignments or partial segment flows.

### Input changes while a calculation is active

- If an occupied building changes stage or capacity while a component calculation is
  active, mark that component dirty but finish the current immutable snapshot. Publish
  its complete result, then enqueue a fresh calculation from the latest input state.
  Do not restart immediately: a growing city must make forward progress.
- If road topology changes, cancel calculations for affected old/new components,
  remove their published traffic results immediately, and enqueue calculations from
  the new topology. Results for unrelated components remain valid.
- Building changes in a component with no active calculation invalidate its published
  result and enqueue a new snapshot.
- Changes are coalesced by component before starting new work. A component has at most
  one active calculation and one dirty-again marker.
- A component snapshot is identified by its road revision/component identity and the
  relevant occupied building inputs. Completion is accepted only if it still belongs
  to that component generation.

## History independence and determinism

For a fixed current road/building snapshot, the published result is exactly the result
of a one-shot full calculation from that snapshot. The result must not depend on the
sequence of earlier edits, how many ticks were spent on previous batches, or whether
the component was marked dirty while a prior calculation was running. Deterministic
ordering is `CellId` for homes and jobs, `SegmentId` for path tie-breaking,
and stable component ordering.

## Work bounds and data structures

- The hard per-tick home budget is 64, including work across multiple components.
- No per-home full scan of the road network. Build/reuse component adjacency once per
  road revision and use bounded graph searches over the relevant component.
- No full city-state scan for each individual home. Snapshot construction and dirty
  discovery happen once per relevant component/input change; processing advances by
  cursor through sorted homes.
- Avoid retaining unbounded per-home path copies when a predecessor tree or compact
  route representation is sufficient.
- Every operation that can scale with the city must have an explicit bound or be
  amortized to a component/revision change.

## Validation

Headless tests must cover:
- Incremental seeded random road/building command sequences produce the same final
  employment and flow result as a separately implemented one-shot oracle.
- Total segment flow equals the sum of workers assigned whose independently
  reconstructed routes traverse each segment.
- Exactly 64 or fewer homes are processed per tick; a larger component requires
  multiple ticks.
- Paused simulation does not advance traffic calculation.
- A building stage change during a calculation lets the old snapshot finish, then
  converges to the new full-recompute result without starvation.
- Road edits cancel affected component work and clear stale published traffic while
  preserving unrelated component results.
- Equal-distance job and route ties follow the stated `CellId`/`SegmentId` ordering.
- Components without road access do not create workers/jobs/routes.

## Benchmark

`traffic_bench.rs` runs in release mode with 5,000 connected road segments and
5,000 occupied residential buildings. It reports the maximum measured simulation
tick duration and total elapsed time for one complete component calculation.
The target for the slowest traffic calculation tick is below 10 ms. The benchmark
must verify its workload and fail if setup does not reach the requested counts.
