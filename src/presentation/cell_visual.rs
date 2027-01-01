//! Read-only, cell-granular projection of zoning and building state.
//!
//! Normal updates are driven exclusively by CellChanged. The full rebuild is reserved for startup
//! and recovery/tests; render frames never scan BuildingState.

use std::collections::BTreeMap;

use bevy::prelude::*;

use crate::simulation::{
    building::{Building, BuildingStage, BuildingState},
    zoning::{CELL_SIZE_MM, CellChanged, CellId, Zone, ZoneCategory, ZoningState},
};

const ZONE_SURFACE_Y: f32 = 0.055;
const BUILDING_BASE_Y: f32 = 0.08;
const BUILDING_LEVEL_HEIGHT: f32 = 4.0;
const CONSTRUCTION_HEIGHT_FACTOR: f32 = 0.45;

#[derive(Resource, Default)]
struct CellVisualIndex {
    entities: BTreeMap<CellId, CellEntities>,
}

#[derive(Default)]
struct CellEntities {
    zone: Option<Entity>,
    building: Option<Entity>,
}

#[derive(Resource)]
struct CellVisualAssets {
    zone_mesh: Handle<Mesh>,
    building_mesh: Handle<Mesh>,
    materials: BTreeMap<ZoneCategory, Handle<StandardMaterial>>,
}

#[derive(Component)]
struct ZoneCellVisual(
    #[cfg_attr(not(test), expect(dead_code, reason = "read by the projection tests"))] CellId,
);

#[derive(Component)]
struct BuildingCellVisual(
    #[cfg_attr(not(test), expect(dead_code, reason = "read by the projection tests"))] CellId,
);

pub(super) struct CellVisualPlugin;

impl Plugin for CellVisualPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CellVisualIndex>()
            .add_systems(
                Startup,
                (create_cell_visual_assets, rebuild_cell_visuals).chain(),
            )
            .add_systems(Update, sync_changed_cells);
    }
}

fn create_cell_visual_assets(world: &mut World) {
    let zone_size = CELL_SIZE_MM as f32 / 1_000.0;
    let zone_mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(Plane3d::default().mesh().size(zone_size, zone_size));
    let building_mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::new(1.0, 1.0, 1.0));
    let mut materials = BTreeMap::new();
    for category in [
        ZoneCategory::Residential,
        ZoneCategory::Commercial,
        ZoneCategory::Industrial,
    ] {
        let color = match category {
            ZoneCategory::Residential => Color::srgb(0.18, 0.58, 0.28),
            ZoneCategory::Commercial => Color::srgb(0.18, 0.38, 0.78),
            ZoneCategory::Industrial => Color::srgb(0.78, 0.48, 0.16),
        };
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color: color,
                perceptual_roughness: 0.92,
                ..default()
            });
        materials.insert(category, material);
    }
    world.insert_resource(CellVisualAssets {
        zone_mesh,
        building_mesh,
        materials,
    });
}

/// Rebuilds all cell visuals from authoritative state. Not called from the frame update loop.
fn rebuild_cell_visuals(
    mut commands: Commands,
    zones: Res<ZoningState>,
    buildings: Res<BuildingState>,
    assets: Res<CellVisualAssets>,
    mut index: ResMut<CellVisualIndex>,
) {
    for entities in index.entities.values() {
        if let Some(entity) = entities.zone {
            commands.entity(entity).despawn();
        }
        if let Some(entity) = entities.building {
            commands.entity(entity).despawn();
        }
    }
    index.entities.clear();
    for (&cell, &zone) in zones.zones() {
        let entities =
            spawn_cell_visuals(&mut commands, cell, zone, buildings.building(cell), &assets);
        index.entities.insert(cell, entities);
    }
}

fn sync_changed_cells(
    mut commands: Commands,
    mut changes: MessageReader<CellChanged>,
    zones: Res<ZoningState>,
    buildings: Res<BuildingState>,
    assets: Res<CellVisualAssets>,
    mut index: ResMut<CellVisualIndex>,
) {
    for CellChanged(cell) in changes.read().copied() {
        if let Some(previous) = index.entities.remove(&cell) {
            if let Some(entity) = previous.zone {
                commands.entity(entity).despawn();
            }
            if let Some(entity) = previous.building {
                commands.entity(entity).despawn();
            }
        }
        let Some(zone) = zones.zone(cell) else {
            continue;
        };
        let entities =
            spawn_cell_visuals(&mut commands, cell, zone, buildings.building(cell), &assets);
        index.entities.insert(cell, entities);
    }
}

fn spawn_cell_visuals(
    commands: &mut Commands,
    cell: CellId,
    zone: Zone,
    building: Option<&Building>,
    assets: &CellVisualAssets,
) -> CellEntities {
    let scale = CELL_SIZE_MM as f32 / 1_000.0;
    let center_x = (cell.x as f32 + 0.5) * scale;
    let center_z = (cell.z as f32 + 0.5) * scale;
    let material = assets.materials[&zone.category].clone();
    let zone_entity = commands
        .spawn((
            Mesh3d(assets.zone_mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform::from_xyz(center_x, ZONE_SURFACE_Y, center_z),
            ZoneCellVisual(cell),
        ))
        .id();
    let building_entity = building.map(|building| {
        let full_height = building.level() as f32 * BUILDING_LEVEL_HEIGHT;
        let height = match building.stage() {
            BuildingStage::Constructing { .. } => full_height * CONSTRUCTION_HEIGHT_FACTOR,
            BuildingStage::Occupied => full_height,
        };
        commands
            .spawn((
                Mesh3d(assets.building_mesh.clone()),
                MeshMaterial3d(material),
                Transform {
                    translation: Vec3::new(center_x, BUILDING_BASE_Y + height * 0.5, center_z),
                    scale: Vec3::new(4.0, height, 4.0),
                    ..default()
                },
                BuildingCellVisual(cell),
            ))
            .id()
    });
    CellEntities {
        zone: Some(zone_entity),
        building: building_entity,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bevy::ecs::system::RunSystemOnce;
    use bevy::prelude::*;

    use crate::simulation::{
        SimulationPlugin,
        building::parse_catalog,
        road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos},
        zoning::{CellId, ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity},
    };

    use super::{
        BuildingCellVisual, CellVisualIndex, ZoneCellVisual, create_cell_visual_assets,
        rebuild_cell_visuals, sync_changed_cells,
    };

    fn test_app() -> App {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        app.insert_resource(
            parse_catalog(include_str!("../../assets/buildings/catalog.ron")).unwrap(),
        );
        app.insert_resource(Assets::<Mesh>::default());
        app.insert_resource(Assets::<StandardMaterial>::default());
        app.init_resource::<CellVisualIndex>();
        create_cell_visual_assets(app.world_mut());
        app.add_systems(Update, sync_changed_cells);
        app
    }

    fn zone_one_cell(app: &mut App) {
        app.world_mut().write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(1),
            start: WorldPos::new(-40_000, 0, 0),
            end: WorldPos::new(40_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        app.world_mut().write_message(ZoneCommand::SetZone {
            id: ZoneCommandId::new(2),
            from: CellId::new(0, 2),
            to: CellId::new(0, 2),
            category: ZoneCategory::Residential,
            density: ZoneDensity::Low,
        });
        app.world_mut().run_schedule(FixedUpdate);
        app.world_mut().run_schedule(Update);
    }

    fn zone_visual_cells(app: &mut App) -> BTreeSet<CellId> {
        let world = app.world_mut();
        let mut query = world.query::<&ZoneCellVisual>();
        query.iter(world).map(|visual| visual.0).collect()
    }

    fn building_visual_cells(app: &mut App) -> BTreeSet<CellId> {
        let world = app.world_mut();
        let mut query = world.query::<&BuildingCellVisual>();
        query.iter(world).map(|visual| visual.0).collect()
    }

    #[test]
    fn incremental_projection_and_full_rebuild_have_equal_entity_sets() {
        let mut incremental = test_app();
        zone_one_cell(&mut incremental);
        let incremental_zones = zone_visual_cells(&mut incremental);
        let incremental_buildings = building_visual_cells(&mut incremental);
        assert_eq!(incremental_zones, BTreeSet::from([CellId::new(0, 2)]));

        let mut rebuilt = test_app();
        zone_one_cell(&mut rebuilt);
        let entities = {
            let world = rebuilt.world_mut();
            let mut query = world
                .query_filtered::<Entity, Or<(With<ZoneCellVisual>, With<BuildingCellVisual>)>>();
            query.iter(world).collect::<Vec<_>>()
        };
        for entity in entities {
            rebuilt.world_mut().entity_mut(entity).despawn();
        }
        rebuilt
            .world_mut()
            .resource_mut::<CellVisualIndex>()
            .entities
            .clear();
        rebuilt
            .world_mut()
            .run_system_once(rebuild_cell_visuals)
            .unwrap();

        assert_eq!(zone_visual_cells(&mut rebuilt), incremental_zones);
        assert_eq!(building_visual_cells(&mut rebuilt), incremental_buildings);
    }
}
