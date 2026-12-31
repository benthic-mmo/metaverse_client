use crate::core_plugin::{MeshUpdateEvent, TextureUpdateEvent};
use crate::mesh::BenthicMeshPlugin;
use crate::plugin::Sockets;
use benthic_protocol::messages::{
    simulator::orphan_objects::OrphanedObject, ui_protocol::UIResponse,
};
use benthic_protocol::session::types::LodTier;
use bevy::asset::io::AssetSourceId;
use bevy::asset::{AssetPath, LoadState, RecursiveDependencyLoadState};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy_gltf::GltfAssetLabel;
use bevy_world_serialization::WorldAssetRoot;
use std::collections::VecDeque;
use std::path::PathBuf;
use uuid::Uuid;

pub struct BenthicObjectPlugin;

#[derive(Component)]
pub struct ObjectData {
    pub id: Uuid,
    pub scene_id: Option<u32>,
    pub scale: Vec3,
    pub position: Vec3,
    pub rotation: Quat,
    pub parent: Option<u32>,
    pub lods: HashMap<LodTier, Entity>,
    pub active: Option<LodTier>,
}

const MAX_IN_FLIGHT: usize = 3;

use std::time::{Duration, Instant};

pub struct PendingChild {
    pub entity: Entity,
    pub scene_id: u32,
    pub since: Instant,
    pub last_reported: Option<Instant>,
}

#[derive(Resource)]
pub struct SceneIDMap {
    pub entities: HashMap<u32, Entity>,
    pub pending_children: HashMap<u32, Vec<PendingChild>>,
    pub spawned: HashMap<Uuid, Entity>,
    pub in_flight: Vec<(Handle<WorldAsset>, Entity)>,
    pub load_queue: VecDeque<QueuedLoad>,
}

pub struct QueuedLoad {
    path: String,
    mesh_child: Entity,
}

impl Plugin for BenthicObjectPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<BenthicMeshPlugin>() {
            app.add_plugins(BenthicMeshPlugin);
        }
        app.insert_resource(SceneIDMap {
            entities: HashMap::new(),
            pending_children: HashMap::new(),
            spawned: HashMap::new(),
            in_flight: Vec::new(),
            load_queue: VecDeque::new(),
        })
        .add_systems(
            Update,
            (handle_mesh_update, drain_load_queue, check_orphaned_objects),
        );
    }
}

pub fn handle_texture_update(mut ev_texture_update: MessageReader<TextureUpdateEvent>) {
    for event in ev_texture_update.read() {
        let update = &event.value;
        info!(
            "Texture update: id={} level={} path={}",
            update.texture_id,
            update.level,
            update.path.display()
        );
    }
}

pub fn handle_mesh_update(
    mut ev_mesh_update: MessageReader<MeshUpdateEvent>,
    mut commands: Commands,
    mut scene_id_map: ResMut<SceneIDMap>,
    mut objects: Query<&mut ObjectData>,
) {
    let mut received = 0;

    for renderable in ev_mesh_update.read() {
        received += 1;
        let object = &renderable.value;
        let object_id = object.full_id.unwrap_or(Uuid::nil());
        let tier = object.level_of_detail;

        let scale = if object.scale.abs_diff_eq(Vec3::ZERO, f32::EPSILON) {
            Vec3::ONE
        } else {
            object.scale
        };

        // Spawn this tier's mesh child once, regardless of new vs. existing root.
        let mesh_child = commands
            .spawn((
                Transform::from_scale(scale),
                Visibility::Hidden,
                Name::new(format!("Mesh {:?}", tier)),
            ))
            .id();

        // Reuse the existing root for this object, or spawn a new one.
        let (root_entity, is_new) = match scene_id_map.spawned.get(&object_id) {
            Some(&entity) => (entity, false),
            None => {
                let entity = commands
                    .spawn((
                        Transform {
                            translation: object.position,
                            rotation: object.rotation,
                            scale: Vec3::ONE,
                        },
                        Visibility::Visible,
                        Name::new("SceneRoot"),
                        Pickable::default(),
                        ObjectData {
                            id: object_id,
                            scene_id: object.scene_id,
                            scale,
                            position: object.position,
                            rotation: object.rotation,
                            parent: object.parent,
                            lods: HashMap::from([(tier, mesh_child)]),
                            active: Some(tier),
                        },
                    ))
                    .id();

                scene_id_map.spawned.insert(object_id, entity);
                // New root: this tier is active, show its mesh child.
                commands.entity(mesh_child).insert(Visibility::Visible);
                (entity, true)
            }
        };

        commands.entity(root_entity).add_child(mesh_child);

        // Existing root: insert the tier and swap active if higher detail.
        if !is_new {
            if let Ok(mut data) = objects.get_mut(root_entity) {
                data.lods.insert(tier, mesh_child);

                let should_activate = match data.active {
                    None => true,
                    Some(current) => tier.weight() < current.weight(),
                };

                if should_activate {
                    let previous = data.active.replace(tier);
                    if let Some(prev_tier) = previous
                        && let Some(&prev_entity) = data.lods.get(&prev_tier)
                    {
                        commands.entity(prev_entity).insert(Visibility::Hidden);
                    }
                    commands.entity(mesh_child).insert(Visibility::Visible);
                }
            }
        }

        // Queue the load.
        scene_id_map.load_queue.push_back(QueuedLoad {
            path: object.path.to_string_lossy().into_owned(),
            mesh_child,
        });

        // Parenting / scene_id registration only on first arrival.
        if is_new {
            let Some(scene_id) = object.scene_id else {
                continue;
            };
            scene_id_map.entities.insert(scene_id, root_entity);

            if let Some(parent_id) = object.parent
                && parent_id != 0
            {
                if let Some(&parent_entity) = scene_id_map.entities.get(&parent_id) {
                    commands.entity(root_entity).insert(ChildOf(parent_entity));
                } else {
                    scene_id_map
                        .pending_children
                        .entry(parent_id)
                        .or_default()
                        .push(PendingChild {
                            entity: root_entity,
                            scene_id,
                            since: Instant::now(),
                            last_reported: None,
                        });
                }
            }

            if let Some(children) = scene_id_map.pending_children.remove(&scene_id) {
                for child in children {
                    commands.entity(child.entity).insert(ChildOf(root_entity));
                }
            }
        }
    }

    if received > 0 {
        info!("Mesh updates: {received} received");
    }
}

/// TODO: This does not work as intended. This crashes the viewer if this is turned on
pub fn check_orphaned_objects(mut scene_id_map: ResMut<SceneIDMap>, _sockets: Res<Sockets>) {
    let timeout = Duration::from_secs(20 * 60);
    let report_interval = Duration::from_secs(10);

    for (parent_id, children) in &mut scene_id_map.pending_children {
        children.retain_mut(|child| {
            let elapsed = child.since.elapsed();

            // Permanently remove objects pending for 20 minutes.
            if elapsed >= timeout {
                warn!(
                    "Removing expired orphan: scene ID {}, missing parent {}",
                    child.scene_id, parent_id
                );
                return false;
            }

            // Report after 10 seconds, then every 10 seconds.
            if elapsed >= report_interval
                && child
                    .last_reported
                    .is_none_or(|last| last.elapsed() >= report_interval)
            {
                let _packet = UIResponse::new_orphaned_object(OrphanedObject {
                    local_id: child.scene_id,
                    parent_id: *parent_id,
                })
                .to_bytes();

                //TODO: no sending to core right now
                //match send_packet_to_core(&packet, &sockets) {
                //    Ok(()) => {
                //        child.last_reported = Some(Instant::now());
                //    }
                //    Err(err) => {
                //        error!("Failed to send OrphanedObject response: {err}");
                //    }
                //}
            }

            true
        });
    }

    scene_id_map
        .pending_children
        .retain(|_, children| !children.is_empty());
}

// this needs to be done this way because of a bug that deadlocks bevy if too many multi-texture
// gltfs spawn at the same time.
fn drain_load_queue(
    asset_server: Res<AssetServer>,
    mut scene_id_map: ResMut<SceneIDMap>,
    mut commands: Commands,
) {
    // Keep each load in-flight until the root asset and all its
    // recursive dependencies have finished loading.
    scene_id_map.in_flight.retain(|(handle, _)| {
        let asset_id = handle.id();

        match asset_server.get_load_state(asset_id) {
            // The root asset is loaded, but its dependencies may not be.
            Some(LoadState::Loaded) => !matches!(
                asset_server.get_recursive_dependency_load_state(asset_id),
                Some(
                    RecursiveDependencyLoadState::Loaded | RecursiveDependencyLoadState::Failed(_)
                )
            ),

            // A failed root asset is no longer consuming a loading slot.
            Some(LoadState::Failed(_)) => false,

            // Still loading, not loaded yet, or not currently tracked.
            None | Some(LoadState::Loading | LoadState::NotLoaded) => true,
        }
    });

    // Only start another load when a slot is available.
    while scene_id_map.in_flight.len() < MAX_IN_FLIGHT {
        let Some(req) = scene_id_map.load_queue.pop_front() else {
            break;
        };

        let asset_path = AssetPath::from_path_buf(PathBuf::from(req.path))
            .with_source(AssetSourceId::Name("fs".into()));

        let handle: Handle<WorldAsset> =
            asset_server.load(GltfAssetLabel::Scene(0).from_asset(asset_path));

        commands
            .entity(req.mesh_child)
            .insert(WorldAssetRoot(handle.clone()));

        scene_id_map.in_flight.push((handle, req.mesh_child));
    }
}
