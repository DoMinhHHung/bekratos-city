//! Read-only traffic projection over stable road segment identities.

use std::collections::BTreeMap;

use bevy::prelude::*;

use crate::{
    presentation::service_overlay::ServiceOverlayMode,
    simulation::{
        road::{RoadNetwork, SegmentId, WorldPos},
        traffic::{TrafficClass, TrafficState},
    },
};

const OVERLAY_HEIGHT: f32 = 0.072;
const ROAD_WIDTH_METRES: f32 = 4.45;

#[derive(Resource)]
struct TrafficOverlayAssets {
    mesh: Handle<Mesh>,
    materials: BTreeMap<TrafficClass, Handle<StandardMaterial>>,
}

#[derive(Resource, Default)]
struct TrafficOverlayIndex {
    segments: BTreeMap<SegmentId, (Entity, TrafficClass)>,
    last_generation: Option<u64>,
    last_revision: Option<u64>,
    was_active: bool,
}

#[derive(Component)]
struct TrafficSegmentOverlay(SegmentId);

pub(crate) struct TrafficOverlayPlugin;

impl Plugin for TrafficOverlayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TrafficOverlayIndex>()
            .add_systems(Startup, create_traffic_overlay_assets)
            .add_systems(Update, sync_traffic_overlay);
    }
}

fn create_traffic_overlay_assets(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mesh = meshes.add(Plane3d::default().mesh().size(1.0, 1.0));
    let materials = [
        (
            TrafficClass::Free,
            Color::srgba(0.08, 0.78, 0.24, 0.75),
        ),
        (
            TrafficClass::Busy,
            Color::srgba(0.98, 0.63, 0.08, 0.80),
        ),
        (
            TrafficClass::Congested,
            Color::srgba(0.90, 0.10, 0.09, 0.86),
        ),
    ]
    .into_iter()
    .map(|(class, color)| {
        (
            class,
            materials.add(StandardMaterial {
                base_color: color,
                alpha_mode: AlphaMode::Blend,
                unlit: true,
                ..default()
            }),
        )
    })
    .collect();
    commands.insert_resource(TrafficOverlayAssets { mesh, materials });
}

fn segment_transform(start: WorldPos, end: WorldPos) -> Transform {
    let start = Vec3::new(
        start.x as f32 / 1_000.0,
        start.y as f32 / 1_000.0,
        start.z as f32 / 1_000.0,
    );
    let end = Vec3::new(
        end.x as f32 / 1_000.0,
        end.y as f32 / 1_000.0,
        end.z as f32 / 1_000.0,
    );
    let delta = end - start;
    Transform {
        translation: Vec3::new(
            (start.x + end.x) * 0.5,
            OVERLAY_HEIGHT,
            (start.z + end.z) * 0.5,
        ),
        rotation: Quat::from_rotation_y((-delta.z).atan2(delta.x)),
        scale: Vec3::new(delta.x.hypot(delta.z), 1.0, ROAD_WIDTH_METRES),
    }
}

fn sync_traffic_overlay(
    mut commands: Commands,
    mode: Res<ServiceOverlayMode>,
    roads: Res<RoadNetwork>,
    traffic: Res<TrafficState>,
    assets: Res<TrafficOverlayAssets>,
    mut index: ResMut<TrafficOverlayIndex>,
) {
    let active = *mode == ServiceOverlayMode::Traffic;
    if !active {
        if index.was_active {
            for (_, (entity, _)) in std::mem::take(&mut index.segments) {
                commands.entity(entity).despawn();
            }
        }
        index.was_active = false;
        index.last_generation = Some(traffic.generation());
        index.last_revision = Some(roads.revision());
        return;
    }

    let topology_changed = index.last_revision != Some(roads.revision());
    let publication_changed = index.last_generation != Some(traffic.generation());
    if !index.was_active || topology_changed || publication_changed {
        let current_ids = roads
            .segments()
            .map(|segment| segment.id())
            .collect::<std::collections::BTreeSet<_>>();
        let removed = index
            .segments
            .keys()
            .filter(|segment| !current_ids.contains(segment))
            .copied()
            .collect::<Vec<_>>();
        for segment in removed {
            if let Some((entity, _)) = index.segments.remove(&segment) {
                commands.entity(entity).despawn();
            }
        }

        for segment in roads.segments() {
            let Some(class) = traffic.segment_class(segment.id()) else {
                if let Some((entity, _)) = index.segments.remove(&segment.id()) {
                    commands.entity(entity).despawn();
                }
                continue;
            };
            let Some(start) = roads.node(segment.start_node()).map(|node| node.position()) else {
                continue;
            };
            let Some(end) = roads.node(segment.end_node()).map(|node| node.position()) else {
                continue;
            };
            let transform = segment_transform(start, end);

            match index.segments.get(&segment.id()).copied() {
                Some((entity, previous_class)) if previous_class == class => {
                    if topology_changed {
                        commands.entity(entity).insert(transform);
                    }
                }
                Some((entity, _)) => {
                    commands.entity(entity).insert((
                        transform,
                        MeshMaterial3d(assets.materials[&class].clone()),
                    ));
                    index.segments.insert(segment.id(), (entity, class));
                }
                None => {
                    let entity = commands
                        .spawn((
                            Mesh3d(assets.mesh.clone()),
                            MeshMaterial3d(assets.materials[&class].clone()),
                            transform,
                            TrafficSegmentOverlay(segment.id()),
                        ))
                        .id();
                    index.segments.insert(segment.id(), (entity, class));
                }
            }
        }
    }

    index.last_generation = Some(traffic.generation());
    index.last_revision = Some(roads.revision());
    index.was_active = true;
}

#[cfg(test)]
mod tests {
    use super::segment_transform;
    use crate::simulation::road::WorldPos;

    #[test]
    fn traffic_segment_projection_uses_integer_world_positions_as_metres() {
        let transform = segment_transform(
            WorldPos::new(0, 0, 0),
            WorldPos::new(8_000, 0, 0),
        );
        assert_eq!(transform.translation.x, 4.0);
        assert_eq!(transform.scale.x, 8.0);
    }
}
