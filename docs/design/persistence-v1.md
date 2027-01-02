# Persistence v1 — Design Contract

## Status and scope

This document defines the first desktop save/load format for Bekratos City. The file
format is RON with an explicit `version: 1`. The simulation crate owns serialization,
deserialization, validation, and state restoration; the game crate owns filesystem I/O,
input handling, HUD feedback, and reconstruction of presentation entities.

No new dependency is permitted. Reuse the existing `ron` and `serde` dependencies
already used by `bekratos-sim`. WebAssembly filesystem save/load is not supported in
v1.

## Persisted source state

Persist only authoritative source state:

- **Road network:** every node and segment, node/segment ID allocators, and road
  revision. Preserve stable `NodeId`/`SegmentId` values, positions, endpoints,
  road type IDs, and node incident-segment relationships.
- **Zones:** each zoned `CellId`, category, and density.
- **Buildings:** cell, definition ID, level, lifecycle stage, and the pending event
  associated with that building (when present). A constructing stage retains its
  completion tick; an occupied building retains its scheduled upgrade/service-retry
  event when one exists.
- **Facilities:** each facility cell and its definition ID. M3 facilities have no
  separate persistent numeric ID allocator.
- **Simulation clock:** authoritative tick and running/paused state.

Do not persist derived or transient state: service coverage/results, traffic/employment
results, road-access indexes, graph/search caches, zoning road snapshots, pending
presentation work, Bevy entities/meshes/material overrides, camera state, HUD state,
tool previews, in-progress tool gestures, transient command messages, or command
outcomes. These are rebuilt, cleared, or discarded after a successful load.

### RON schema

The top-level document is a named record with `version: 1` and strict unknown-field
rejection. Its payload contains named `road`, `zones`, `buildings`, `facilities`,
and `clock` fields matching the persisted state above.

IDs are serialized as their numeric values inside a private simulation DTO; callers
must not construct private ID wrappers. Store road revision and both next-ID allocator
values verbatim. Store a building's definition ID and level explicitly so load can
validate both against the current building catalog. A building's pending event is
represented as an optional absolute simulation tick.

The DTO and all conversion code remain private to `bekratos-sim`. The game crate must
not serialize private simulation fields itself or duplicate domain validation.

## Save ownership and file operations

The simulation crate exposes a narrow save/load API over simulation-owned state:

- Create a consistent snapshot and serialize it to RON.
- Parse a RON document and produce a fully validated replacement state without
  mutating the active world.
- Apply a validated replacement as one state replacement operation.

The game crate performs file operations only:

- `F5`: save to `saves/quicksave.ron`.
- `F9`: load from `saves/quicksave.ron`.
- Add `/saves/` to `.gitignore`.
- Save by creating the `saves/` directory, writing the complete payload to a temporary
  file in that same directory, flushing/syncing it, and renaming it to
  `quicksave.ron`. Do not truncate the last valid save before the temporary write has
  completed.
- Report directory, write, sync, rename, read, parse, and validation failures in the
  HUD. Never report success before the file operation and simulation action complete.

On WebAssembly, F5/F9 do not attempt filesystem access. The HUD explicitly reports
`Save/load unavailable in WASM`. Desktop save/load remains available on supported
native targets.

## Load validation and atomicity

Loading is a transaction. Parse and validate the complete document, construct all
replacement resources, and only then replace active simulation state. No active
resource, cache, message queue, or presentation state may be changed during parsing
or validation.

Reject the document before mutation when any of the following is true:

1. RON is malformed, required fields are missing, unknown fields are present, or
   `version` is not exactly 1.
2. Road IDs are duplicated or invalid; a node/segment reference is missing; segment
   endpoints, geometry, or road type are invalid; node incident-segment sets do not
   exactly match the segments; road topology invariants fail; or either allocator is
   not greater than every ID already allocated in its namespace.
3. A zone is outside supported zoning bounds or fails the existing M1/M2 zoning
   validity and road-frontage rules against the loaded road network.
4. A building has no matching zone, its zone category/density does not match the
   definition, its definition ID is absent from the current catalog, its stored level
   differs from that definition's level, or its stage/event combination is invalid.
5. A pending building event refers to a missing building, is duplicated, is inconsistent
   with a constructing completion tick, or is incompatible with the building's
   lifecycle/upgrade schedule. Rebuild the reverse pending-event index from the
   validated per-building events; do not serialize a duplicate index.
6. A facility definition ID is absent from the current facility catalog, the facility
   cell is invalid under M3 placement rules, or its cell conflicts with another
   persisted occupancy rule.
7. The tick or pause state cannot be represented by the current simulation types.

All cross-resource and cross-record relationships must be validated against the loaded
candidate snapshot, not against the current active world. In particular, zone/building/
facility validation must use the candidate roads and zones.

If parsing or any validation fails, the active simulation state remains byte-for-byte
equivalent at the domain-state level: roads, allocators, revisions, zones, buildings,
facilities, tick, and pause state remain unchanged. Existing service/traffic caches and
presentation entities also remain untouched on a rejected load. The HUD displays the
error.

After the full candidate passes validation, replace the authoritative resources in one
exclusive simulation operation. Rebuild derived building indexes such as the empty
zoned-cell set and pending-event reverse index from the validated source records. Do
not replay user commands to reconstruct the saved source state.

## Successful-load reconciliation

Only after state replacement succeeds:

- Clear service and traffic/employment results and all derived road/service/traffic
  indexes and search caches. Schedule full recalculation from the newly loaded source
  state; M3 services and M4a traffic must converge to the same results as a fresh
  calculation.
- Rebuild zoning's road-derived snapshot/index from the loaded road network.
- Discard transient queued commands and stale command outcomes that target the previous
  world. Do not serialize or replay them.
- Cancel all in-progress tool gestures and previews in the game crate.
- Reconcile presentation from authoritative state: remove stale road/node/zone/building/
  facility entities and recreate the complete current projection. Do not rely on
  previously spawned entities or cached mesh/material overrides.
- Restore the saved simulation tick and running/paused state. Do not advance the
  simulation clock as part of the load itself.

The load operation must not partially replace state if rebuilding any derived cache
fails. Derived recalculation is scheduled after the validated source replacement; until
it completes, consumers see no stale derived service/traffic data from the previous
world.

## Validation

Headless tests in `bekratos-sim` must cover:

- Save and load a populated world; all persisted source state is equal after round-trip,
  including IDs, allocators, road revision, building stages/events, tick, and pause.
- Save a world, run it for N fixed ticks, and compare it with a separately loaded copy
  run for the same N ticks. The resulting source state and deterministic outcomes must
  be identical.
- Reject each corruption class independently: malformed RON, unsupported version,
  unknown fields, broken road topology/incidence, allocator not above an existing ID,
  invalid zone, missing/mismatched building definition or zone, invalid stage/event
  pairing, missing/duplicate/orphan pending event, missing facility definition, and
  invalid/conflicting facility cell.
- For every rejected file, assert that all active source resources remain unchanged.
  Include a test with non-empty service/traffic caches to prove a failed load does not
  clear them.
- A successful load rebuilds derived indexes and schedules service/traffic recalculation
  without persisting those results.
- When M4a has been merged into `main` before this branch is integrated, add an
  integration test that loads a save and verifies the recomputed traffic/employment
  result matches a fresh oracle calculation.

Game-crate tests must cover F5/F9 path handling, temporary-file replacement, visible
errors, WASM-unavailable feedback, and complete presentation/tool-state reconciliation
after a successful load.

## Explicit non-goals

No save migration beyond version 1, autosave, multiple save slots, cloud sync, mod
content, user-selectable paths, or WebAssembly browser-storage backend is included.
