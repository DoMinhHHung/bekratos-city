# Road Presentation + Tool — M1b

**Design status:** Accepted implementation contract  
**Milestone:** M1b — Road Presentation + Tool  
**Owners:** `src/presentation` and `src/ui`  
**Prerequisite:** M1a is Done and merged to `main` (PR #7, merge commit `fb0fd4c531fec9ef77662e0bf572e54ea1031965`).

This document defines the game-crate presentation and input layer for the already authoritative M1a
road simulation. It does not authorize changes to `bekratos-sim`.

## 1. Scope

M1b adds only:
- A controllable RTS camera and temporary flat ground.
- A read-only visual projection for road nodes and straight road segments.
- A two-click road-construction tool and click-to-remove interaction.
- A minimal HUD for mode, cursor coordinates, and correlated command results.
- Headless tests for the presentation/input logic.

Out of scope: simulation API or behavior changes, zoning, buildings, traffic, save/load, curves,
elevated terrain, spatial indexes, new crates, road profiles/catalogues, and gameplay beyond the
listed road interactions.

## 2. World and rendering units

- One Bevy world unit equals one metre.
- `WorldPos.x` in millimetres maps to Bevy world `X`, and `WorldPos.z` maps to Bevy world `Z`.
- M1a positions are planar: `WorldPos.y == 0`; the rendered road plane is Bevy `Y = 0`.
- Presentation converts millimetres to metres using `metres = millimetres / 1,000`. Floating point is used only
  for transforms and render geometry, never to alter simulation coordinates or topology.
- The temporary ground is a flat `4,000 m × 4,000 m` plane centered at the origin.
  It has no simulation component, bounds, or terrain data.
- Road width is a Presentation constant of `4 m`. It does not change `RoadNetwork` or road type.
- Road mesh surfaces are raised slightly above the ground plane to avoid z-fighting. Node discs are
  centered on the same plane with a small positive vertical offset.

## 3. Camera rig

The fixed startup camera is replaced by a rig with a target point, yaw, and bounded zoom distance.
Its pitch is fixed; the player cannot tilt the camera.

Controls:
- `WASD` or arrow keys move the target parallel to the camera's horizontal view direction.
- `Q` and `E` rotate yaw.
- Mouse wheel changes zoom distance.
- Zoom is clamped to explicit minimum and maximum distances.

Camera motion uses `Time<Real>`, not the default/virtual `Time`. Real time is not affected by game
pause or relative game speed, so pausing or using 2x/3x simulation speed does not change camera
movement. Camera math (view-relative movement, yaw normalization, and zoom clamping) is kept in
pure functions and tested separately.

Camera code may update its own rig and camera transform only. It must not read mutably or write
`RoadNetwork`, and it must not update `SimulationClock`.

## 4. Read-only road mesh projection

`src/presentation/road_mesh.rs` is a projection of the complete current `RoadNetwork`:

- Keep a deterministic `SegmentId -> Entity` index and a `NodeId -> Entity` index.
- On a network revision change, compare both indexes with the current state. Spawn missing
  entities, update transforms for existing identities, and despawn entities whose IDs disappeared.
- Do not use `RoadOutcome` as the sole synchronization input. The current state is sufficient to
  reconstruct the entire presentation from an empty set of visual entities.
- Every segment shares one quad mesh and one segment material. Segment length, orientation, and
  midpoint are represented by its `Transform`; there is no per-segment mesh allocation.
- Every node shares one disk mesh. Node identity is stored on the visual entity.
- Convert node positions from integer millimetres to metre-valued Bevy transforms only at this
  boundary.
- No Presentation or UI system may use `ResMut<RoadNetwork>`.

The revision is the invalidation signal. A rejected command does not advance the network revision,
so it must not change the visual entity set.

## 5. Road Tool input and commands

The tool has two modes:
- `1`: Build.
- `2`: Remove.
- `Esc` or right-click: cancel the in-progress action. The current mode remains selected.

Build mode uses two left clicks. The first records the start `WorldPos`; the second submits one
`RoadCommand::BuildStraight` using the stored start and current cursor coordinate. The initial
tool uses `RoadTypeId::new(1)`, matching the existing M1a command contract.

Remove mode uses one left click. It selects the closest finite road segment whose centreline is no
more than `4 m` from the cursor point, then submits one `RoadCommand::RemoveSegment`. If two
segments are equally close, the smaller `SegmentId` wins. A click with no eligible segment sends
no command.

A UI-owned resource allocates monotonically increasing `RoadCommandId` values. The matching
`RoadCommandResult` is identified only by `command_id`; the UI does not assume result FIFO order.

### 5.1 Cursor ray conversion

There is one conversion function from a world ray to the ground-plane `WorldPos`:
1. Reject non-finite ray origin/direction values.
2. Reject a parallel ray (`direction.y == 0`).
3. Reject an upward ray (`direction.y > 0`); the ray must travel down toward the plane.
4. Intersect with Bevy world `Y = 0`, requiring a finite, non-negative ray parameter.
5. Round `X` and `Z` to the nearest millimetre (Rust's `round`, ties away from zero), set
   `y = 0`, and return `WorldPos`.

If any step fails, there is no cursor world coordinate and no command can be emitted.

Mouse commands are accepted only while the primary window is focused and the cursor is inside its
client area. Losing focus or moving the cursor outside the window prevents command submission.

## 6. Preview and HUD

When Build mode has a start point, draw a gizmo line from that point to the current cursor point.
Use separate valid/invalid colors based on read-only `RoadNetwork::plan`; preview never applies a
plan and never sends a message.

Cache the preview result by the pair:
- Current cursor coordinate quantized to integer millimetres.
- Current `RoadNetwork::revision()`.

Call `plan` again only when either key changes, or after starting or cancelling an action (which invalidates the cached preview because the start point changes). The HUD shows the actual cursor `WorldPos`; it does
not display an inferred snapped endpoint because M1a does not expose that presentation detail.

The small HUD shows the selected tool mode and the latest command result associated with its
`RoadCommandId`. Rejections show a human-readable name for the corresponding `RoadError`.

## 7. Test contract

Headless tests must cover:

### Camera
- View-relative movement follows yaw and is independent of frame rate through an explicit delta.
- Zoom is clamped at both ends.
- Running camera input does not change `RoadNetwork` or `SimulationClock`.

### Road mesh projection
- After build, split, and remove, visual entity ID sets exactly match `RoadNetwork` segment and
  node ID sets.
- A split updates the transform associated with the preserved original `SegmentId`.
- A rejected command leaves the visual entity sets unchanged.
- Rebuilding the projection from empty indexes/entities produces the same entity ID sets.

### Road Tool
- Ray conversion handles positive and negative coordinates and millimetre rounding.
- Parallel, upward, non-finite, and behind-origin intersections are rejected.
- Remove selection chooses the nearest segment within `4 m`, with ties resolved by smaller
  `SegmentId`.
- Cancelling an incomplete build sends no command.
- One completed action sends exactly one command and observes exactly one matching result through
  `app.update()`.

All tests run without a window or renderer. Manual visual verification is recorded separately and
must not be claimed unless performed on a running `cargo run -p bekratos-city` application.


### 5.2 Known limitation: remove after a queued split

The UI resolves a remove click to a `SegmentId` against the current read-only network, then sends
that ID through the existing M1a command contract. If a build that splits that segment is queued
before the remove command in the same 100 ms fixed-tick window, M1a preserves the original ID on
one split piece. The later remove therefore removes the piece retaining that ID, which may not be
the piece nearest the original click location. The current command contract carries no geometric
selection point or expected segment revision, so M1b cannot safely disambiguate this case without
changing the simulation API. This is a known limitation; fixing it is deferred to a separately
scoped simulation-contract change. M1b does not attempt to work around it by predicting topology.
