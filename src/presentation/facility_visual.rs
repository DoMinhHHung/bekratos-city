//! Read-only projection of placed facilities, one shared cylinder mesh coloured by kind.

use std::collections::BTreeMap;

use bevy::prelude::*;

use crate::simulation::{
    facility::{FacilityCatalog, FacilityKind, FacilityState},
    zoning::{CELL_SIZE_MM, CellId},
};

const RADIUS_METRES: f32 = 3.0;
const HEIGHT_METRES: f32 = 7.0;

const KIND_COLORS: [(FacilityKind, Color); 8] = [
    (FacilityKind::Electricity, Color::srgb(0.98, 0.82, 0.10)),
    (FacilityKind::Water, Color::srgb(0.10, 0.78, 0.90)),
    (FacilityKind::Sewage, Color::srgb(0.50, 0.32, 0.16)),
    (FacilityKind::Waste, Color::srgb(0.35, 0.38, 0.12)),
    (FacilityKind::Police, Color::srgb(0.08, 0.14, 0.55)),
    (FacilityKind::Fire, Color::srgb(0.85, 0.12, 0.08)),
    (FacilityKind::Health, Color::srgb(0.95, 0.95, 0.95)),
    (FacilityKind::Education, Color::srgb(0.55, 0.20, 0.70)),
];

#[derive(Resource)]
struct FacilityVisualAssets {
    mesh: Handle<Mesh>,
    materials: BTreeMap<FacilityKind, Handle<StandardMaterial>>,
}

#[derive(Resource, Default)]
struct FacilityVisualIndex(BTreeMap<CellId, (Entity, FacilityKind)>);

pub(crate) struct FacilityVisualPlugin;

impl Plugin for FacilityVisualPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FacilityVisualIndex>()
            .add_systems(Startup, create_facility_assets)
            .add_systems(Update, sync_facility_visuals);
    }
}

fn create_facility_assets(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.insert_resource(FacilityVisualAssets {
        mesh: meshes.add(Cylinder::new(RADIUS_METRES, HEIGHT_METRES)),
        materials: KIND_COLORS
            .into_iter()
            .map(|(kind, color)| (kind, materials.add(color)))
            .collect(),
    });
}

fn sync_facility_visuals(
    mut commands: Commands,
    facilities: Res<FacilityState>,
    catalog: Option<Res<FacilityCatalog>>,
    assets: Res<FacilityVisualAssets>,
    mut index: ResMut<FacilityVisualIndex>,
) {
    let Some(catalog) = catalog else {
        return;
    };
    if !facilities.is_changed() && !catalog.is_changed() {
        return;
    }
    let wanted = facilities
        .facilities()
        .iter()
        .filter_map(|(cell, facility)| {
            let definition = catalog.definition(facility.definition_id())?;
            Some((*cell, definition.kind))
        })
        .collect::<BTreeMap<_, _>>();

    index.0.retain(|cell, (entity, kind)| {
        let keep = wanted.get(cell) == Some(kind);
        if !keep {
            commands.entity(*entity).despawn();
        }
        keep
    });
    let size = CELL_SIZE_MM as f32 / 1_000.0;
    for (cell, kind) in wanted {
        index.0.entry(cell).or_insert_with(|| {
            let entity = commands
                .spawn((
                    Mesh3d(assets.mesh.clone()),
                    MeshMaterial3d(assets.materials[&kind].clone()),
                    Transform::from_xyz(
                        (cell.x as f32 + 0.5) * size,
                        HEIGHT_METRES / 2.0,
                        (cell.z as f32 + 0.5) * size,
                    ),
                ))
                .id();
            (entity, kind)
        });
    }
}

#[cfg(test)]
mod tests {
    use bevy::app::FixedUpdate;
    use bevy::prelude::*;

    use super::{FacilityVisualIndex, create_facility_assets, sync_facility_visuals};
    use crate::simulation::{
        SimulationPlugin,
        facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog},
        road::{RoadCommand, RoadCommandId, RoadNetwork, RoadTypeId, WorldPos},
        zoning::CellId,
    };

    #[test]
    fn visuals_follow_placement_removal_and_road_invalidation() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        app.insert_resource(
            parse_facility_catalog(include_str!("../../assets/services/facilities.ron")).unwrap(),
        );
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<FacilityVisualIndex>()
            .add_systems(Startup, create_facility_assets)
            .add_systems(Update, sync_facility_visuals);
        app.world_mut().write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(1),
            start: WorldPos::new(0, 0, 0),
            end: WorldPos::new(100_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        for (id, x) in [(2, 1), (3, 5)] {
            app.world_mut().write_message(FacilityCommand::Place {
                id: FacilityCommandId::new(id),
                cell: CellId::new(x, 1),
                definition_id: "clinic".to_owned(),
            });
        }
        app.world_mut().run_schedule(FixedUpdate);
        app.update();
        assert_eq!(app.world().resource::<FacilityVisualIndex>().0.len(), 2);

        app.world_mut().write_message(FacilityCommand::Remove {
            id: FacilityCommandId::new(4),
            cell: CellId::new(1, 1),
        });
        app.world_mut().run_schedule(FixedUpdate);
        app.update();
        assert_eq!(app.world().resource::<FacilityVisualIndex>().0.len(), 1);

        let segment_id = app
            .world()
            .resource::<RoadNetwork>()
            .segments()
            .next()
            .unwrap()
            .id();
        app.world_mut().write_message(RoadCommand::RemoveSegment {
            id: RoadCommandId::new(5),
            segment_id,
        });
        app.world_mut().run_schedule(FixedUpdate);
        app.update();
        assert!(app.world().resource::<FacilityVisualIndex>().0.is_empty());
    }
}
