//! Read-only visualization of M3 utility and public-service allocation.

use std::collections::BTreeMap;

use bevy::prelude::*;

use crate::simulation::{
    building::{BuildingStage, BuildingState},
    service::{ServiceCoverage, ServiceState, UtilityAllocation},
    zoning::{CELL_SIZE_MM, CellChanged, CellId},
};

const OVERLAY_HEIGHT: f32 = 0.067;
const OVERLAY_SIZE_MM: f32 = CELL_SIZE_MM as f32 - 500.0;

#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServiceOverlayMode {
    #[default]
    Off,
    Utilities,
    Services,
}

impl ServiceOverlayMode {
    pub(crate) fn cycle(&mut self) {
        *self = match self {
            Self::Off => Self::Utilities,
            Self::Utilities => Self::Services,
            Self::Services => Self::Off,
        };
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Utilities => "Utilities",
            Self::Services => "Public services",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum OverlayColor {
    UtilityFull,
    UtilityPartial,
    UtilityMissing,
    ServicePresent,
    ServiceMissing,
}

#[derive(Resource)]
struct OverlayAssets {
    mesh: Handle<Mesh>,
    materials: BTreeMap<OverlayColor, Handle<StandardMaterial>>,
}

#[derive(Resource, Default)]
struct OverlayIndex {
    entities: BTreeMap<CellId, (Entity, OverlayColor)>,
    last_service_recomputations: u64,
}

#[derive(Component)]
struct ServiceOverlayVisual(
    #[cfg_attr(not(test), expect(dead_code, reason = "read by the overlay projection tests"))]
    CellId,
);

pub(crate) struct ServiceOverlayPlugin;

impl Plugin for ServiceOverlayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ServiceOverlayMode>()
            .init_resource::<OverlayIndex>()
            .add_systems(Startup, create_overlay_assets)
            .add_systems(
                Update,
                (cycle_overlay_mode, sync_service_overlay).chain(),
            );
    }
}

fn cycle_overlay_mode(
    keys: Res<ButtonInput<KeyCode>>,
    mut mode: ResMut<ServiceOverlayMode>,
) {
    if keys.just_pressed(KeyCode::KeyO) {
        mode.cycle();
    }
}

fn create_overlay_assets(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mesh = meshes.add(
        Plane3d::default()
            .mesh()
            .size(OVERLAY_SIZE_MM / 1_000.0, OVERLAY_SIZE_MM / 1_000.0),
    );
    let colors = [
        (OverlayColor::UtilityFull, Color::srgba(0.08, 0.78, 0.22, 0.66)),
        (OverlayColor::UtilityPartial, Color::srgba(0.98, 0.63, 0.08, 0.70)),
        (OverlayColor::UtilityMissing, Color::srgba(0.88, 0.12, 0.10, 0.70)),
        (OverlayColor::ServicePresent, Color::srgba(0.12, 0.42, 0.95, 0.68)),
        (OverlayColor::ServiceMissing, Color::srgba(0.42, 0.44, 0.48, 0.48)),
    ];
    let materials = colors
        .into_iter()
        .map(|(kind, color)| {
            let material = materials.add(StandardMaterial {
                base_color: color,
                alpha_mode: AlphaMode::Blend,
                unlit: true,
                ..default()
            });
            (kind, material)
        })
        .collect();
    commands.insert_resource(OverlayAssets { mesh, materials });
}

fn service_overlay_color(
    mode: ServiceOverlayMode,
    utility: Option<UtilityAllocation>,
    coverage: Option<ServiceCoverage>,
) -> Option<OverlayColor> {
    match mode {
        ServiceOverlayMode::Off => None,
        ServiceOverlayMode::Utilities => Some(match utility {
            Some(allocation) if allocation.fully_supplied => OverlayColor::UtilityFull,
            Some(_) => OverlayColor::UtilityPartial,
            None => OverlayColor::UtilityMissing,
        }),
        ServiceOverlayMode::Services => Some(if coverage.is_some_and(|value| {
            value.police || value.fire || value.health || value.education
        }) {
            OverlayColor::ServicePresent
        } else {
            OverlayColor::ServiceMissing
        }),
    }
}

fn sync_service_overlay(
    mut commands: Commands,
    mut changes: MessageReader<CellChanged>,
    mode: Res<ServiceOverlayMode>,
    buildings: Res<BuildingState>,
    services: Res<ServiceState>,
    assets: Res<OverlayAssets>,
    mut index: ResMut<OverlayIndex>,
) {
    let changed_cells = changes
        .read()
        .map(|change| change.0)
        .collect::<std::collections::BTreeSet<_>>();
    let recomputations = services.recomputed_components();
    let full_rebuild = mode.is_changed()
        || recomputations != index.last_service_recomputations;
    index.last_service_recomputations = recomputations;
    if !full_rebuild && changed_cells.is_empty() {
        return;
    }

    let cells = if full_rebuild {
        index
            .entities
            .keys()
            .chain(buildings.buildings().keys())
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
    } else {
        changed_cells
    };

    for cell in cells {
        let wanted = if matches!(mode.as_ref(), ServiceOverlayMode::Off) {
            None
        } else {
            buildings
                .building(cell)
                .filter(|building| building.stage() == BuildingStage::Occupied)
                .and_then(|_| {
                    service_overlay_color(
                        *mode,
                        services.utility_allocation(cell),
                        services.service_coverage(cell),
                    )
                })
        };

        match (index.entities.get(&cell).copied(), wanted) {
            (Some((_, current)), Some(next)) if current == next => {}
            (Some((entity, _)), Some(next)) => {
                commands
                    .entity(entity)
                    .insert(MeshMaterial3d(assets.materials[&next].clone()));
                index.entities.insert(cell, (entity, next));
            }
            (Some((entity, _)), None) => {
                commands.entity(entity).despawn();
                index.entities.remove(&cell);
            }
            (None, Some(next)) => {
                let size = CELL_SIZE_MM as f32 / 1_000.0;
                let entity = commands
                    .spawn((
                        Mesh3d(assets.mesh.clone()),
                        MeshMaterial3d(assets.materials[&next].clone()),
                        Transform::from_xyz(
                            (cell.x as f32 + 0.5) * size,
                            OVERLAY_HEIGHT,
                            (cell.z as f32 + 0.5) * size,
                        ),
                        ServiceOverlayVisual(cell),
                    ))
                    .id();
                index.entities.insert(cell, (entity, next));
            }
            (None, None) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OverlayColor, ServiceOverlayMode, service_overlay_color};
    use crate::simulation::service::{ServiceCoverage, UtilityAllocation};

    #[test]
    fn overlay_mode_cycles_off_utilities_services_and_back() {
        let mut mode = ServiceOverlayMode::Off;
        mode.cycle();
        assert_eq!(mode, ServiceOverlayMode::Utilities);
        mode.cycle();
        assert_eq!(mode, ServiceOverlayMode::Services);
        mode.cycle();
        assert_eq!(mode, ServiceOverlayMode::Off);
    }

    #[test]
    fn utility_overlay_distinguishes_full_partial_and_missing_supply() {
        assert_eq!(
            service_overlay_color(
                ServiceOverlayMode::Utilities,
                Some(UtilityAllocation {
                    electricity: 2,
                    water: 2,
                    sewage: 2,
                    waste: 1,
                    fully_supplied: true,
                }),
                None,
            ),
            Some(OverlayColor::UtilityFull)
        );
        assert_eq!(
            service_overlay_color(
                ServiceOverlayMode::Utilities,
                Some(UtilityAllocation::default()),
                None,
            ),
            Some(OverlayColor::UtilityPartial)
        );
        assert_eq!(
            service_overlay_color(ServiceOverlayMode::Utilities, None, None),
            Some(OverlayColor::UtilityMissing)
        );
    }

    #[test]
    fn service_overlay_distinguishes_covered_and_uncovered_cells() {
        assert_eq!(
            service_overlay_color(
                ServiceOverlayMode::Services,
                None,
                Some(ServiceCoverage {
                    police: false,
                    fire: false,
                    health: true,
                    education: false,
                }),
            ),
            Some(OverlayColor::ServicePresent)
        );
        assert_eq!(
            service_overlay_color(
                ServiceOverlayMode::Services,
                None,
                Some(ServiceCoverage::default()),
            ),
            Some(OverlayColor::ServiceMissing)
        );
        assert_eq!(
            service_overlay_color(ServiceOverlayMode::Off, None, None),
            None
        );
    }
}
