//! Read-only projection of the complete simulation road network into shared render assets.

use std::collections::BTreeMap;

use bevy::prelude::*;

use crate::simulation::road::{NodeId, RoadNetwork, SegmentId, WorldPos};

const ROAD_WIDTH_METRES: f32 = 4.0;
const ROAD_SURFACE_HEIGHT_METRES: f32 = 0.03;
const NODE_SURFACE_HEIGHT_METRES: f32 = 0.045;
const NODE_RADIUS_METRES: f32 = ROAD_WIDTH_METRES / 2.0;

#[derive(Resource, Default)]
struct RoadMeshIndex {
    segments: BTreeMap<SegmentId, Entity>,
    nodes: BTreeMap<NodeId, Entity>,
    last_revision: Option<u64>,
}

#[derive(Resource, Clone)]
struct RoadMeshAssets {
    segment_mesh: Handle<Mesh>,
    segment_material: Handle<StandardMaterial>,
    node_mesh: Handle<Mesh>,
    node_material: Handle<StandardMaterial>,
}

#[derive(Component, Clone, Copy)]
struct SegmentVisual(SegmentId);

#[derive(Component, Clone, Copy)]
struct NodeVisual(NodeId);

pub(crate) fn invalidate_after_load(world: &mut World) {
    if let Some(mut index) = world.get_resource_mut::<RoadMeshIndex>() {
        index.last_revision = None;
    }
}

pub(super) struct RoadMeshPlugin;

impl Plugin for RoadMeshPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RoadMeshIndex>()
            .add_systems(Startup, create_road_mesh_assets)
            .add_systems(Update, sync_road_meshes);
    }
}

fn create_road_mesh_assets(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.insert_resource(RoadMeshAssets {
        segment_mesh: meshes.add(Plane3d::default().mesh().size(1.0, 1.0)),
        segment_material: materials.add(StandardMaterial {
            base_color: Color::srgb(0.16, 0.17, 0.18),
            perceptual_roughness: 1.0,
            ..default()
        }),
        node_mesh: meshes.add(Circle::new(NODE_RADIUS_METRES)),
        node_material: materials.add(StandardMaterial {
            base_color: Color::srgb(0.23, 0.24, 0.25),
            perceptual_roughness: 1.0,
            ..default()
        }),
    });
}

fn sync_road_meshes(
    mut commands: Commands,
    network: Res<RoadNetwork>,
    assets: Res<RoadMeshAssets>,
    mut index: ResMut<RoadMeshIndex>,
    segment_visuals: Query<&SegmentVisual>,
    node_visuals: Query<&NodeVisual>,
) {
    let revision = network.revision();
    if index.last_revision == Some(revision) {
        return;
    }

    let network_segment_ids: std::collections::BTreeSet<_> =
        network.segments().map(|segment| segment.id()).collect();
    let removed_segments: Vec<_> = index
        .segments
        .keys()
        .filter(|id| !network_segment_ids.contains(id))
        .copied()
        .collect();
    for id in removed_segments {
        if let Some(entity) = index.segments.remove(&id) {
            commands.entity(entity).despawn();
        }
    }

    for segment in network.segments() {
        let start = network
            .node(segment.start_node())
            .expect("road segment start node must exist")
            .position();
        let end = network
            .node(segment.end_node())
            .expect("road segment end node must exist")
            .position();
        let transform = segment_transform(start, end);

        if let Some(entity) = index.segments.get(&segment.id()).copied() {
            let entity_matches = segment_visuals
                .get(entity)
                .is_ok_and(|visual| visual.0 == segment.id());
            if entity_matches {
                commands.entity(entity).insert(transform);
            } else {
                commands
                    .entity(entity)
                    .insert((transform, SegmentVisual(segment.id())));
            }
        } else {
            let entity = commands
                .spawn((
                    Mesh3d(assets.segment_mesh.clone()),
                    MeshMaterial3d(assets.segment_material.clone()),
                    transform,
                    SegmentVisual(segment.id()),
                ))
                .id();
            index.segments.insert(segment.id(), entity);
        }
    }

    let network_node_ids: std::collections::BTreeSet<_> =
        network.nodes().map(|node| node.id()).collect();
    let removed_nodes: Vec<_> = index
        .nodes
        .keys()
        .filter(|id| !network_node_ids.contains(id))
        .copied()
        .collect();
    for id in removed_nodes {
        if let Some(entity) = index.nodes.remove(&id) {
            commands.entity(entity).despawn();
        }
    }

    for node in network.nodes() {
        let transform = node_transform(node.position());
        if let Some(entity) = index.nodes.get(&node.id()).copied() {
            let entity_matches = node_visuals
                .get(entity)
                .is_ok_and(|visual| visual.0 == node.id());
            if entity_matches {
                commands.entity(entity).insert(transform);
            } else {
                commands
                    .entity(entity)
                    .insert((transform, NodeVisual(node.id())));
            }
        } else {
            let entity = commands
                .spawn((
                    Mesh3d(assets.node_mesh.clone()),
                    MeshMaterial3d(assets.node_material.clone()),
                    transform,
                    NodeVisual(node.id()),
                ))
                .id();
            index.nodes.insert(node.id(), entity);
        }
    }

    index.last_revision = Some(revision);
}

fn world_position_metres(position: WorldPos) -> Vec3 {
    Vec3::new(
        position.x as f32 / 1_000.0,
        position.y as f32 / 1_000.0,
        position.z as f32 / 1_000.0,
    )
}

fn segment_transform(start: WorldPos, end: WorldPos) -> Transform {
    let start = world_position_metres(start);
    let end = world_position_metres(end);
    let delta = end - start;
    let length = delta.x.hypot(delta.z);
    let yaw = (-delta.z).atan2(delta.x);

    Transform {
        translation: Vec3::new(
            (start.x + end.x) * 0.5,
            ROAD_SURFACE_HEIGHT_METRES,
            (start.z + end.z) * 0.5,
        ),
        rotation: Quat::from_rotation_y(yaw),
        scale: Vec3::new(length, 1.0, ROAD_WIDTH_METRES),
    }
}

fn node_transform(position: WorldPos) -> Transform {
    let mut translation = world_position_metres(position);
    translation.y = NODE_SURFACE_HEIGHT_METRES;
    Transform {
        translation,
        rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
        ..default()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bevy::app::FixedUpdate;
    use bevy::prelude::*;

    use crate::simulation::{
        SimulationPlugin,
        road::{RoadCommand, RoadCommandId, RoadNetwork, RoadTypeId, SegmentId, WorldPos},
    };

    use super::{
        NODE_RADIUS_METRES, NodeVisual, RoadMeshAssets, RoadMeshIndex, SegmentVisual,
        create_road_mesh_assets, sync_road_meshes,
    };

    fn test_app() -> App {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);

        let mut meshes = Assets::<Mesh>::default();
        let segment_mesh = meshes.add(Plane3d::default().mesh().size(1.0, 1.0));
        let node_mesh = meshes.add(Circle::new(NODE_RADIUS_METRES));
        let mut materials = Assets::<StandardMaterial>::default();
        let segment_material = materials.add(Color::srgb(0.16, 0.17, 0.18));
        let node_material = materials.add(Color::srgb(0.23, 0.24, 0.25));

        app.insert_resource(RoadMeshAssets {
            segment_mesh,
            segment_material,
            node_mesh,
            node_material,
        });
        app.init_resource::<RoadMeshIndex>();
        app.add_systems(Update, sync_road_meshes);
        app
    }

    fn send_command(app: &mut App, command: RoadCommand) {
        app.world_mut()
            .write_message(command)
            .expect("road command message resource must be initialized");
        app.world_mut().run_schedule(FixedUpdate);
        app.world_mut().run_schedule(Update);
    }

    fn segment_ids(app: &mut App) -> BTreeSet<SegmentId> {
        let world = app.world_mut();
        let mut query = world.query::<&SegmentVisual>();
        query.iter(world).map(|visual| visual.0).collect()
    }

    fn node_ids(app: &mut App) -> BTreeSet<crate::simulation::road::NodeId> {
        let world = app.world_mut();
        let mut query = world.query::<&NodeVisual>();
        query.iter(world).map(|visual| visual.0).collect()
    }

    fn assert_projection_matches_network(app: &mut App) {
        let expected_segments: BTreeSet<_> = app
            .world()
            .resource::<RoadNetwork>()
            .segments()
            .map(|segment| segment.id())
            .collect();
        let expected_nodes: BTreeSet<_> = app
            .world()
            .resource::<RoadNetwork>()
            .nodes()
            .map(|node| node.id())
            .collect();
        assert_eq!(segment_ids(app), expected_segments);
        assert_eq!(node_ids(app), expected_nodes);
    }

    fn branch_segment_id(app: &App) -> SegmentId {
        let network = app.world().resource::<RoadNetwork>();
        network
            .segments()
            .find(|segment| {
                let start = network.node(segment.start_node()).unwrap().position();
                let end = network.node(segment.end_node()).unwrap().position();
                (start == WorldPos::new(0, 0, 12_000) && end == WorldPos::new(0, 0, 0))
                    || (end == WorldPos::new(0, 0, 12_000) && start == WorldPos::new(0, 0, 0))
            })
            .expect("branch segment must exist")
            .id()
    }

    fn clear_visual_projection(app: &mut App) {
        let entities = {
            let world = app.world_mut();
            let mut query =
                world.query_filtered::<Entity, Or<(With<SegmentVisual>, With<NodeVisual>)>>();
            query.iter(world).collect::<Vec<_>>()
        };
        for entity in entities {
            app.world_mut().entity_mut(entity).despawn();
        }
        app.world_mut().insert_resource(RoadMeshIndex::default());
    }

    #[test]
    fn build_split_remove_reconcile_shared_entities_and_rebuild_from_state() {
        let mut app = test_app();

        send_command(
            &mut app,
            RoadCommand::BuildStraight {
                id: RoadCommandId::new(1),
                start: WorldPos::new(-12_000, 0, 0),
                end: WorldPos::new(12_000, 0, 0),
                road_type: RoadTypeId::new(1),
            },
        );
        assert_projection_matches_network(&mut app);
        let original_id = app
            .world()
            .resource::<RoadNetwork>()
            .segments()
            .next()
            .unwrap()
            .id();
        let original_entity = app
            .world()
            .resource::<RoadMeshIndex>()
            .segments
            .get(&original_id)
            .copied()
            .unwrap();

        send_command(
            &mut app,
            RoadCommand::BuildStraight {
                id: RoadCommandId::new(2),
                start: WorldPos::new(0, 0, 12_000),
                end: WorldPos::new(0, 0, 0),
                road_type: RoadTypeId::new(1),
            },
        );
        assert_projection_matches_network(&mut app);

        let index = app.world().resource::<RoadMeshIndex>();
        let updated_original_entity = *index
            .segments
            .get(&original_id)
            .expect("the split must preserve the original SegmentId");
        assert_eq!(updated_original_entity, original_entity);
        let updated_length = app
            .world()
            .get::<Transform>(updated_original_entity)
            .unwrap()
            .scale
            .x;
        assert!((updated_length - 12.0).abs() < 0.001);

        let segment_entity_ids: BTreeSet<_> = index.segments.values().copied().collect();
        let segment_mesh_ids: BTreeSet<_> = {
            let world = app.world_mut();
            let mut query = world.query::<(&SegmentVisual, &Mesh3d)>();
            query.iter(world).map(|(_, mesh)| mesh.id()).collect()
        };
        assert_eq!(segment_mesh_ids.len(), 1);
        assert_eq!(segment_entity_ids.len(), 3);

        let unchanged_segments = segment_ids(&mut app);
        let unchanged_nodes = node_ids(&mut app);
        let revision_before_rejection = app.world().resource::<RoadNetwork>().revision();
        send_command(
            &mut app,
            RoadCommand::BuildStraight {
                id: RoadCommandId::new(3),
                start: WorldPos::new(0, 0, 0),
                end: WorldPos::new(1_000, 0, 1_000),
                road_type: RoadTypeId::new(1),
            },
        );
        assert_eq!(
            app.world().resource::<RoadNetwork>().revision(),
            revision_before_rejection
        );
        assert_eq!(segment_ids(&mut app), unchanged_segments);
        assert_eq!(node_ids(&mut app), unchanged_nodes);

        let branch_id = branch_segment_id(&app);
        send_command(
            &mut app,
            RoadCommand::RemoveSegment {
                id: RoadCommandId::new(4),
                segment_id: branch_id,
            },
        );
        assert_projection_matches_network(&mut app);
        assert_eq!(segment_ids(&mut app).len(), 2);
        assert_eq!(node_ids(&mut app).len(), 3);

        clear_visual_projection(&mut app);
        app.world_mut().run_schedule(Update);
        assert_projection_matches_network(&mut app);
    }

    #[test]
    fn every_segment_uses_the_same_material_and_nodes_share_one_mesh() {
        let mut app = test_app();
        send_command(
            &mut app,
            RoadCommand::BuildStraight {
                id: RoadCommandId::new(1),
                start: WorldPos::new(0, 0, 0),
                end: WorldPos::new(8_000, 0, 0),
                road_type: RoadTypeId::new(1),
            },
        );

        let world = app.world_mut();
        let mut segment_query =
            world.query::<(&SegmentVisual, &Mesh3d, &MeshMaterial3d<StandardMaterial>)>();
        let segment_assets: Vec<_> = segment_query
            .iter(world)
            .map(|(_, mesh, material)| (mesh.id(), material.id()))
            .collect();
        assert!(!segment_assets.is_empty());
        assert!(
            segment_assets
                .iter()
                .all(|asset| *asset == segment_assets[0])
        );

        let world = app.world_mut();
        let mut node_query =
            world.query::<(&NodeVisual, &Mesh3d, &MeshMaterial3d<StandardMaterial>)>();
        let node_assets: Vec<_> = node_query
            .iter(world)
            .map(|(_, mesh, material)| (mesh.id(), material.id()))
            .collect();
        assert_eq!(node_assets.len(), 2);
        assert!(node_assets.iter().all(|asset| *asset == node_assets[0]));
    }

    #[test]
    fn startup_asset_creation_registers_shared_meshes_once() {
        let meshes = Assets::<Mesh>::default();
        let materials = Assets::<StandardMaterial>::default();
        let mut app = App::new();
        app.insert_resource(meshes);
        app.insert_resource(materials);
        app.add_systems(Startup, create_road_mesh_assets);
        app.update();
        assert!(app.world().contains_resource::<RoadMeshAssets>());
    }
}
