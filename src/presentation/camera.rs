//! Player camera rig and presentation-only ground.

use bevy::input::InputSystems;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::light::GlobalAmbientLight;
use bevy::prelude::*;
use bevy::time::{Real, Time};

const GROUND_SIZE_METRES: f32 = 4_000.0;
const CAMERA_MOVE_SPEED: f32 = 80.0;
const CAMERA_ROTATE_SPEED: f32 = 1.2;
const CAMERA_ZOOM_SPEED: f32 = 24.0;
const CAMERA_MIN_DISTANCE: f32 = 20.0;
const CAMERA_MAX_DISTANCE: f32 = 1_200.0;
const SCROLL_PIXELS_PER_LINE: f32 = 100.0;
const AMBIENT_BRIGHTNESS: f32 = 900.0;
const CAMERA_PITCH_RADIANS: f32 = 0.959_931_1;

#[derive(Resource, Debug, Clone, Copy)]
struct CameraRig {
    target: Vec3,
    yaw_radians: f32,
    zoom_distance: f32,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            yaw_radians: 0.0,
            zoom_distance: 180.0,
        }
    }
}

#[derive(Component)]
struct MainCamera;

pub(super) struct CameraPlugin;

impl Plugin for CameraPlugin {
    fn build(&self, app: &mut App) {
        // Lifts faces turned away from the sun, which are otherwise nearly black.
        app.insert_resource(GlobalAmbientLight {
            brightness: AMBIENT_BRIGHTNESS,
            ..default()
        });
        app.init_resource::<CameraRig>()
            .add_systems(Startup, spawn_camera_and_ground)
            .add_systems(PreUpdate, update_camera_rig.after(InputSystems));
    }
}

fn spawn_camera_and_ground(
    mut commands: Commands,
    rig: Res<CameraRig>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Mesh3d(
            meshes.add(
                Plane3d::default()
                    .mesh()
                    .size(GROUND_SIZE_METRES, GROUND_SIZE_METRES),
            ),
        ),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.24, 0.29, 0.25),
            perceptual_roughness: 1.0,
            ..default()
        })),
    ));

    commands.spawn((
        DirectionalLight::default(),
        Transform::from_xyz(-120.0, 180.0, 100.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    commands.spawn((Camera3d::default(), camera_transform(&rig), MainCamera));
}

fn update_camera_rig(
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel_events: MessageReader<MouseWheel>,
    time: Res<Time<Real>>,
    mut rig: ResMut<CameraRig>,
    mut cameras: Query<&mut Transform, With<MainCamera>>,
) {
    let delta_seconds = time.delta_secs();
    let delta_seconds = if delta_seconds.is_finite() {
        delta_seconds.max(0.0)
    } else {
        0.0
    };

    let horizontal = axis_value(
        keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight),
        keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft),
    );
    let vertical = axis_value(
        keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp),
        keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown),
    );
    rig.target = move_target(
        rig.target,
        rig.yaw_radians,
        Vec2::new(horizontal, vertical),
        delta_seconds,
    );

    let rotate = axis_value(keys.pressed(KeyCode::KeyE), keys.pressed(KeyCode::KeyQ));
    rig.yaw_radians = (rig.yaw_radians + rotate * CAMERA_ROTATE_SPEED * delta_seconds)
        .rem_euclid(std::f32::consts::TAU);

    let scroll_delta = wheel_events
        .read()
        .map(|event| scroll_lines(event.unit, event.y))
        .filter(|value| value.is_finite())
        .sum::<f32>();
    rig.zoom_distance = clamp_zoom_distance(rig.zoom_distance, scroll_delta);

    let transform = camera_transform(&rig);
    for mut camera_transform in &mut cameras {
        *camera_transform = transform;
    }
}

fn scroll_lines(unit: MouseScrollUnit, amount: f32) -> f32 {
    match unit {
        MouseScrollUnit::Line => amount,
        MouseScrollUnit::Pixel => amount / SCROLL_PIXELS_PER_LINE,
    }
}

fn axis_value(positive: bool, negative: bool) -> f32 {
    match (positive, negative) {
        (true, false) => 1.0,
        (false, true) => -1.0,
        _ => 0.0,
    }
}

fn move_target(target: Vec3, yaw_radians: f32, input: Vec2, delta_seconds: f32) -> Vec3 {
    if !delta_seconds.is_finite() || delta_seconds <= 0.0 {
        return target;
    }

    let input = input.clamp_length_max(1.0);
    let (sin_yaw, cos_yaw) = yaw_radians.sin_cos();
    let forward = Vec3::new(-sin_yaw, 0.0, -cos_yaw);
    let right = Vec3::new(cos_yaw, 0.0, -sin_yaw);
    target + (right * input.x + forward * input.y) * CAMERA_MOVE_SPEED * delta_seconds
}

fn clamp_zoom_distance(distance: f32, scroll_delta: f32) -> f32 {
    let distance = if distance.is_finite() {
        distance
    } else {
        CAMERA_MAX_DISTANCE
    };
    let scroll_delta = if scroll_delta.is_finite() {
        scroll_delta
    } else {
        0.0
    };
    (distance - scroll_delta * CAMERA_ZOOM_SPEED).clamp(CAMERA_MIN_DISTANCE, CAMERA_MAX_DISTANCE)
}

fn camera_transform(rig: &CameraRig) -> Transform {
    let horizontal_distance = rig.zoom_distance * CAMERA_PITCH_RADIANS.cos();
    let height = rig.zoom_distance * CAMERA_PITCH_RADIANS.sin();
    let (sin_yaw, cos_yaw) = rig.yaw_radians.sin_cos();
    let eye = rig.target
        + Vec3::new(
            sin_yaw * horizontal_distance,
            height,
            cos_yaw * horizontal_distance,
        );
    Transform::from_translation(eye).looking_at(rig.target, Vec3::Y)
}

#[cfg(test)]
mod tests {
    use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
    use bevy::prelude::*;
    use bevy::time::{Real, Time};

    use crate::simulation::{SimulationPlugin, road::RoadNetwork, schedule::SimulationClock};

    use super::{
        CAMERA_MAX_DISTANCE, CAMERA_MIN_DISTANCE, CameraRig, MainCamera, clamp_zoom_distance,
        move_target, scroll_lines, update_camera_rig,
    };

    #[test]
    fn movement_follows_horizontal_view_direction() {
        let forward = move_target(Vec3::ZERO, 0.0, Vec2::Y, 1.0);
        assert!((forward.x).abs() < 0.001);
        assert!((forward.z + 80.0).abs() < 0.001);

        let rotated_forward = move_target(Vec3::ZERO, std::f32::consts::FRAC_PI_2, Vec2::Y, 1.0);
        assert!((rotated_forward.x + 80.0).abs() < 0.001);
        assert!((rotated_forward.z).abs() < 0.001);
    }

    #[test]
    fn diagonal_movement_is_normalized_and_zero_delta_does_not_move() {
        let diagonal = move_target(Vec3::ZERO, 0.0, Vec2::ONE, 1.0);
        assert!((diagonal.length() - 80.0).abs() < 0.001);

        let unchanged = move_target(Vec3::ONE, 0.0, Vec2::Y, 0.0);
        assert_eq!(unchanged, Vec3::ONE);
    }

    #[test]
    fn movement_is_proportional_to_elapsed_time() {
        let input = Vec2::new(1.0, 1.0);
        let one_step = move_target(Vec3::ZERO, 0.7, input, 1.0);
        let half = move_target(Vec3::ZERO, 0.7, input, 0.5);
        let two_steps = move_target(half, 0.7, input, 0.5);

        assert!(one_step.distance(two_steps) < 0.001);
        assert!((half.length() - 40.0).abs() < 0.001);
    }

    #[test]
    fn zoom_is_clamped_to_both_limits() {
        assert_eq!(
            clamp_zoom_distance(CAMERA_MIN_DISTANCE + 1.0, 10.0),
            CAMERA_MIN_DISTANCE
        );
        assert_eq!(
            clamp_zoom_distance(CAMERA_MAX_DISTANCE - 1.0, -10.0),
            CAMERA_MAX_DISTANCE
        );
    }

    #[test]
    fn pixel_scrolling_is_scaled_to_wheel_notches() {
        assert_eq!(scroll_lines(MouseScrollUnit::Line, 1.0), 1.0);
        assert_eq!(scroll_lines(MouseScrollUnit::Pixel, 100.0), 1.0);
    }

    #[test]
    fn camera_input_does_not_mutate_road_network_or_simulation_clock() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        app.insert_resource(Time::<Real>::default());
        app.init_resource::<ButtonInput<KeyCode>>();
        app.add_message::<MouseWheel>();
        app.init_resource::<CameraRig>();
        app.world_mut().spawn((MainCamera, Transform::default()));
        app.add_systems(Update, update_camera_rig);

        let network_before = app.world().resource::<RoadNetwork>().clone();
        let tick_before = app.world().resource::<SimulationClock>().tick();

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        app.world_mut().run_schedule(Update);

        assert_eq!(app.world().resource::<RoadNetwork>(), &network_before);
        assert_eq!(
            app.world().resource::<SimulationClock>().tick(),
            tick_before
        );
    }
}
