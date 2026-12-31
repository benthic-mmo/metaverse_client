use crate::COORDINATE_CONVERSION;
use crate::actors::SessionActor;
use crate::avatar::AddObjectToAvatar;
use crate::download_queue::{
    PriorityHint, face_pbr_materials, face_textures_or_fallback, resolve_asset,
};
use crate::session::OutgoingPacket;
use crate::ui_interactions::SendUIMessage;
use actix::Addr;
use actix::AsyncContext;
use actix::WrapFuture;
use actix::{Handler, Message};
use benthic_default_asset_converter::no_geometry_mesh_path;
use benthic_protocol::avatar::types::AttachmentData;
use benthic_protocol::messages::simulator::orphan_objects::OrphanedObject;
use benthic_protocol::messages::ui_protocol::UIMessage;
use benthic_protocol::messages::world::mesh_update::MeshType;
use benthic_protocol::messages::world::mesh_update::MeshUpdate;
use benthic_protocol::objects::types::ObjectInstanceInfo;
use benthic_protocol::session::storage::AgentId;
use benthic_protocol::session::storage::BenthicDirs;
use benthic_protocol::session::storage::ObjectId;
use benthic_protocol::session::types::{AssetKey, BlockSpan, LodTier};
use log::{error, info, warn};
use metaverse_avatar::avatar::Avatar;
use metaverse_messages::http::mesh::{MeshManifest, Skin};
use metaverse_messages::packet::packet_protocol::Packet;
use metaverse_messages::udp::object::improved_terse_object_update::ImprovedTerseObjectUpdate;
use metaverse_messages::udp::object::object_update_cached::ObjectUpdateCached;
use metaverse_messages::udp::object::request_multiple_objects::RequestMultipleObjects;
use metaverse_objects::mesh::handle_mesh_avatar_object;
use metaverse_objects::mesh::handle_mesh_object;
use metaverse_objects::mesh::mesh_from_json;
use metaverse_objects::object_updates::AvatarAttachment;
use metaverse_objects::object_updates::CachedObjectUpdateType;
use metaverse_objects::object_updates::MeshObjectData;
use metaverse_objects::object_updates::ObjectUpdateAction;
use metaverse_objects::object_updates::ParametricPrimData;
use metaverse_objects::object_updates::RenderMeshData;
use metaverse_objects::object_updates::RenderObjectJSONData;
use metaverse_objects::object_updates::SculptObjectData;
use metaverse_objects::object_updates::object_update_cached;
use metaverse_objects::parametric_prim::handler::handle_parametric_prim_avatar_object;
use metaverse_objects::parametric_prim::handler::handle_parametric_prim_object;
use metaverse_objects::sculpt_object::handle_sculpt_object;
use metaverse_store::cache::object::ObjectCache;
use metaverse_store::errors::InventoryError;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

/// Message for handling object updates of type mesh
///
/// This message handles the whole process of resolving the assets required to build a mesh.
/// This message waits on each download using the async await, only re-awakening after all of the
/// required objects have fully downloaded.
///
/// # Cause
/// - Object update with type Mesh comes in from the udp packet reader
///
/// # Effect
/// [`GetAsset`] via [`resolve_asset`]
/// [`RenderBlankMeshMessage`] if the mesh download fails
/// [`RenderObjectMessage`]
#[derive(Message, Clone)]
#[rtype(result = "()")]
pub struct MeshObjectUpdate(pub MeshObjectData);
impl Handler<MeshObjectUpdate> for SessionActor {
    type Result = ();
    fn handle(&mut self, mut msg: MeshObjectUpdate, ctx: &mut Self::Context) {
        let Some(session) = self.session.as_mut() else {
            return;
        };

        let cache = self.cache.clone();
        let dirs = self.session_context.dirs.clone();
        let addr = ctx.address();
        let avatars = session.avatars.clone();

        ctx.spawn(
            async move {
                // if the object is an object parented to an avatar, set its attachment data
                if let Some(parent_id) = msg.0.object_info.parent_id
                    && let Some(attachment) = try_attach_to_avatar(
                        &cache.object,
                        parent_id,
                        &CachedObjectUpdateType::Mesh(msg.0.clone()),
                        &avatars,
                    )
                    .await
                {
                    msg.0.avatar_attachment = Some(attachment);
                }

                let sculpt = ObjectId(msg.0.sculpt_id);

                let base_dir = if let Some(av) = msg.0.avatar_attachment.as_ref() {
                    match dirs.ensure_agent_dir(AgentId(av.agent_id)) {
                        Ok(d) => d,
                        Err(err) => {
                            error!("MeshObjectUpdate failed: {:?}", err);
                            return;
                        }
                    }
                } else {
                    match dirs.ensure_object_dir(sculpt) {
                        Ok(d) => d,
                        Err(err) => {
                            error!("MeshObjectUpdate failed: {:?}", err);
                            return;
                        }
                    }
                };

                // for each LOD that exists on disk, give its data to the UI.
                let mut missing: Vec<LodTier> = Vec::new();
                for tier in LodTier::ALL {
                    let path = if let Some(av) = msg.0.avatar_attachment.as_ref() {
                        dirs.agent_object_lod_gltf(AgentId(av.agent_id), sculpt, tier)
                    } else {
                        dirs.object_lod_gltf(sculpt, tier)
                    };
                    if tokio::fs::try_exists(&path).await.unwrap_or_else(|err| {
                        warn!("Failed to check glTF existence: {:?}", err);
                        false
                    }) {
                        addr.do_send(RenderObjectMessage(RenderMeshData {
                            asset_id: msg.0.sculpt_id,
                            object: msg.0.object_info.clone(),
                            mesh_path: Some(path),
                            base_dir: base_dir.clone(),
                            retry_count: 0,
                            download: None,
                            level_of_detail: tier,
                        }));
                    } else {
                        missing.push(tier);
                    }
                }
                // if there are no LODs missing, then we have no need to make any further requests.
                // this will speed things up by not waiting on web requests we don't need to make.
                if missing.is_empty() {
                    return;
                }

                // we know now that we have things we need to download.
                // cache the object update in case orphaned objects need to find it later
                if let Err(err) = cache_object_update(
                    &cache.object,
                    CachedObjectUpdateType::Mesh(msg.0.clone()),
                    &dirs,
                )
                .await
                {
                    error!("Failed to cache object update: {err}");
                }

                let hint = PriorityHint {
                    object_position: Some(msg.0.object_info.position),
                    dependency_boost: 0,
                };

                // fetch and parse the 4kb manifest of the mesh object (this 4kb is firestorm's solution)
                let manifest_path = match resolve_asset(
                    addr.clone(),
                    AssetKey::MeshManifest(msg.0.sculpt_id),
                    hint.clone(),
                )
                .await
                {
                    Ok(path) => path,
                    Err(e) => {
                        error!("Mesh manifest download failed: {e}");
                        addr.do_send(RenderBlankMeshMessage {
                            dirs: dirs.clone(),
                            asset_id: msg.0.sculpt_id,
                            object: msg.0.object_info,
                            avatar_attachment: msg.0.avatar_attachment,
                        });
                        return;
                    }
                };

                let manifest_bytes = match tokio::fs::read(&manifest_path).await {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        error!("Failed to read mesh manifest {}: {e}", msg.0.sculpt_id);
                        return;
                    }
                };

                let manifest = match MeshManifest::parse(&manifest_bytes) {
                    Ok(m) => m,
                    Err(e) => {
                        error!("Failed to parse mesh manifest {}: {e:?}", msg.0.sculpt_id);
                        addr.do_send(RenderBlankMeshMessage {
                            dirs: dirs.clone(),
                            asset_id: msg.0.sculpt_id,
                            object: msg.0.object_info,
                            avatar_attachment: msg.0.avatar_attachment,
                        });
                        return;
                    }
                };

                // We now know which LODs the object actually has, and which ones we need to download.
                let to_download: Vec<(LodTier, BlockSpan)> = missing
                    .iter()
                    .filter_map(|tier| manifest.lods.get(tier).map(|span| (*tier, *span)))
                    .collect();

                // Every available tier in the mesh has already been downloaded, and sent to the
                // UI, but the object did not contain all of the default LODs.
                // there is nothing left to do here, so return.
                if to_download.is_empty() {
                    return;
                }

                // fetch and decode skin if present. This must complete before any LOD,
                // since LOD decode reads weights against skin.joints.
                // this is a blocking await that prevents the futures from spawning to download the
                // LODs.
                let skin = if let Some(span) = manifest.skin {
                    match resolve_asset(
                        addr.clone(),
                        AssetKey::MeshSkin(msg.0.sculpt_id, span),
                        hint.clone(),
                    )
                    .await
                    {
                        Ok(skin_path) => match tokio::fs::read(&skin_path).await {
                            Ok(bytes) => match Skin::from_bytes(&bytes) {
                                Ok(s) => Some(s),
                                Err(e) => {
                                    error!("Failed to decode skin {}: {e:?}", msg.0.sculpt_id);
                                    None
                                }
                            },
                            Err(e) => {
                                error!("Failed to read skin {}: {e}", msg.0.sculpt_id);
                                None
                            }
                        },
                        Err(e) => {
                            error!("Skin download failed: {e}");
                            None
                        }
                    }
                } else {
                    None
                };

                // retrieve textures and materials, since they are global over all of the LODs.
                let texture_future = face_textures_or_fallback(&addr, &msg.0.texture, hint.clone());
                let materials_future =
                    face_pbr_materials(&addr, &msg.0.pbr_materials, hint.clone());
                let (texture_paths, material_paths) =
                    tokio::join!(texture_future, materials_future);

                let texture_paths = Arc::new(texture_paths);
                let material_paths = Arc::new(material_paths);

                // begin retrieving all of the LODs.
                for (tier, span) in to_download {
                    let addr = addr.clone();
                    let cache = cache.clone();
                    let dirs = dirs.clone();
                    let msg_data = msg.0.clone();
                    let hint = hint.clone();
                    let skin = skin.clone();
                    let texture_paths = Arc::clone(&texture_paths);
                    let material_paths = Arc::clone(&material_paths);
                    let is_avatar = msg.0.avatar_attachment.is_some();

                    tokio::spawn(async move {
                        // download the LOD onto the disk
                        let lod_path = match resolve_asset(
                            addr.clone(),
                            AssetKey::MeshLod(msg_data.sculpt_id, tier, span),
                            hint.clone(),
                        )
                        .await
                        {
                            Ok(p) => p,
                            Err(e) => {
                                error!(
                                    "LOD {tier:?} download failed for {}: {e}",
                                    msg_data.sculpt_id
                                );
                                addr.do_send(RenderBlankMeshMessage {
                                    dirs: dirs.clone(),
                                    asset_id: msg_data.sculpt_id,
                                    object: msg_data.object_info.clone(),
                                    avatar_attachment: msg_data.avatar_attachment.clone(),
                                });
                                return;
                            }
                        };
                        // read the cached bytes
                        let lod_bytes = match tokio::fs::read(&lod_path).await {
                            Ok(b) => b,
                            Err(e) => {
                                error!("Failed to read LOD {}: {e}", msg_data.sculpt_id);
                                return;
                            }
                        };

                        // if it's an avatar, build the mesh using the avatar path
                        if is_avatar {
                            let action = match handle_mesh_avatar_object(
                                cache,
                                &msg_data,
                                &dirs,
                                lod_bytes.into(),
                                tier,
                                skin,
                                texture_paths.as_ref().clone(),
                                material_paths.as_ref().clone(),
                            )
                            .await
                            {
                                Ok(a) => a,
                                Err(e) => {
                                    error!("Avatar mesh processing failed: {e:?}");
                                    return;
                                }
                            };
                            if let ObjectUpdateAction::AvatarObject(action) = action {
                                addr.do_send(AddObjectToAvatar(action));
                            }
                        }
                        // if not, build it as a regular mesh object.
                        else {
                            let action = match handle_mesh_object(
                                cache,
                                &msg_data,
                                &dirs,
                                lod_bytes.into(),
                                tier,
                                skin,
                                texture_paths.as_ref().clone(),
                                material_paths.as_ref().clone(),
                            )
                            .await
                            {
                                Ok(a) => a,
                                Err(e) => {
                                    error!("Mesh object processing failed: {e:?}");
                                    return;
                                }
                            };
                            if let ObjectUpdateAction::Render(action) = action {
                                addr.do_send(RenderObjectMessage(action));
                            }
                        }
                    });
                }
            }
            .into_actor(self),
        );
    }
}

/// Message for handling object updates of type parametric prim
///
/// This message handles the whole process of resolving the assets required to build a parametric prim.
/// This message waits on each download using the async await, only re-awakening after all of the
/// required objects have fully downloaded.
///
/// # Cause
/// - Object update with type Parametric Prim comes in from the udp packet reader
///
/// # Effect
/// [`GetAsset`] via [`resolve_asset`]
/// [`RenderBlankMeshMessage`] if the mesh download fails
/// [`RenderObjectMessage`]
#[derive(Message, Clone)]
#[rtype(result = "()")]
pub struct ParametricPrimObjectUpdate(pub ParametricPrimData);
impl Handler<ParametricPrimObjectUpdate> for SessionActor {
    type Result = ();

    fn handle(&mut self, mut msg: ParametricPrimObjectUpdate, ctx: &mut Self::Context) {
        let Some(session) = self.session.as_ref() else {
            return;
        };

        let dirs = self.session_context.dirs.clone();
        let addr = ctx.address();
        let avatars = session.avatars.clone();
        let cache = self.cache.clone();

        ctx.spawn(
            async move {
                if let Some(parent_id) = msg.0.object_info.parent_id
                    && let Some(attachment) = try_attach_to_avatar(
                        &cache.object,
                        parent_id,
                        &CachedObjectUpdateType::Prim(msg.0.clone()),
                        &avatars,
                    )
                    .await
                {
                    msg.0.avatar_attachment = Some(attachment);
                }

                if let Err(err) = cache_object_update(
                    &cache.object,
                    CachedObjectUpdateType::Prim(msg.0.clone()),
                    &dirs,
                )
                .await
                {
                    error!("Failed to cache object update: {err}");
                }

                let hint = PriorityHint {
                    object_position: Some(msg.0.object_info.position),
                    dependency_boost: 0,
                };
                let texture_future = face_textures_or_fallback(&addr, &msg.0.texture, hint.clone());
                let materials_future = face_pbr_materials(&addr, &msg.0.pbr_materials, hint);
                let (texture_paths, material_paths) =
                    tokio::join!(texture_future, materials_future);

                if let Some(_avatar_data) = msg.0.avatar_attachment.as_ref() {
                    handle_parametric_prim_avatar_object().await;
                } else {
                    let actions = match handle_parametric_prim_object(
                        &dirs,
                        &msg.0,
                        texture_paths,
                        material_paths,
                        msg.0.object_info.full_id,
                    )
                    .await
                    {
                        Ok(a) => a,
                        Err(e) => {
                            error!("Parametric prim processing failed: {e:?}");
                            addr.do_send(RenderBlankMeshMessage {
                                dirs: dirs.clone(),
                                asset_id: msg.0.object_info.full_id,
                                object: msg.0.object_info,
                                avatar_attachment: msg.0.avatar_attachment,
                            });
                            return;
                        }
                    };
                    for action in actions {
                        if let ObjectUpdateAction::Render(data) = action {
                            addr.do_send(RenderObjectMessage(data));
                        }
                    }
                }
            }
            .into_actor(self),
        );
    }
}

/// Message for handling object updates of type sculpt object
///
/// This message handles the whole process of resolving the assets required to build a sculpt object.
/// This message waits on each download using the async await, only re-awakening after all of the
/// required objects have fully downloaded.
///
/// # Cause
/// - Object update with type Sculpt Object comes in from the udp packet reader
///
/// # Effect
/// [`GetAsset`] via [`resolve_asset`]
/// [`RenderBlankMeshMessage`] if the mesh download fails
/// [`RenderObjectMessage`]
#[derive(Debug, Message, Clone)]
#[rtype(result = "()")]
pub struct SculptObjectUpdate(pub SculptObjectData);
impl Handler<SculptObjectUpdate> for SessionActor {
    type Result = ();

    fn handle(&mut self, mut msg: SculptObjectUpdate, ctx: &mut Self::Context) {
        let Some(session) = self.session.as_ref() else {
            return;
        };

        let dirs = self.session_context.dirs.clone();
        let addr = ctx.address();
        let avatars = session.avatars.clone();
        let cache = self.cache.clone();

        ctx.spawn(
            async move {
                if let Some(parent_id) = msg.0.object_info.parent_id
                    && let Some(attachment) = try_attach_to_avatar(
                        &cache.object,
                        parent_id,
                        &CachedObjectUpdateType::Sculpt(msg.0.clone()),
                        &avatars,
                    )
                    .await
                {
                    msg.0.avatar_attachment = Some(attachment);
                }

                if let Err(err) = cache_object_update(
                    &cache.object,
                    CachedObjectUpdateType::Sculpt(msg.0.clone()),
                    &dirs,
                )
                .await
                {
                    error!("Failed to cache object update: {err}");
                }

                let hint = PriorityHint {
                    object_position: Some(msg.0.object_info.position),
                    dependency_boost: 0,
                };

                let sculpt_id = msg.0.data.texture_id;
                let sculpt_future = resolve_asset(
                    addr.clone(),
                    AssetKey::SculptTexture(sculpt_id),
                    hint.clone(),
                );
                let materials_future =
                    face_pbr_materials(&addr, &msg.0.pbr_materials, hint.clone());
                let face_textures_future = face_textures_or_fallback(&addr, &msg.0.texture, hint);

                let (sculpt_result, texture_paths, material_paths) =
                    tokio::join!(sculpt_future, face_textures_future, materials_future);

                let sculpt_path = match sculpt_result {
                    Ok(path) => path,
                    Err(e) => {
                        error!("Sculpt texture download failed: {e}");
                        addr.do_send(RenderBlankMeshMessage {
                            dirs: dirs.clone(),
                            asset_id: sculpt_id,
                            object: msg.0.object_info,
                            avatar_attachment: msg.0.avatar_attachment,
                        });
                        return;
                    }
                };

                if let Some(_avatar_data) = msg.0.avatar_attachment.as_ref() {
                    // deferred until avatar finalize
                } else {
                    let actions = match handle_sculpt_object(
                        &dirs,
                        &sculpt_path,
                        &msg.0,
                        texture_paths,
                        material_paths,
                        sculpt_id,
                    )
                    .await
                    {
                        Ok(a) => a,
                        Err(e) => {
                            error!("Sculpt object processing failed: {e:?}");
                            addr.do_send(RenderBlankMeshMessage {
                                dirs: dirs.clone(),
                                asset_id: sculpt_id,
                                object: msg.0.object_info,
                                avatar_attachment: msg.0.avatar_attachment,
                            });
                            return;
                        }
                    };
                    for action in actions {
                        if let ObjectUpdateAction::Render(data) = action {
                            addr.do_send(RenderObjectMessage(data));
                        }
                    }
                }
            }
            .into_actor(self),
        );
    }
}

/// Message for handling improved terse object update packets
///
/// TODO: currently unimplemented
///
/// # Cause
/// - ImprovedTerseObjectUpdate packet received from UDP socket
#[derive(Debug, Message)]
#[rtype(result = "()")]
pub struct HandleImprovedTerseObjectUpdate {
    /// The improved terse object update packet to handle
    pub improved_terse_object_update: ImprovedTerseObjectUpdate,
}
impl Handler<HandleImprovedTerseObjectUpdate> for SessionActor {
    type Result = ();
    fn handle(
        &mut self,
        _msg: HandleImprovedTerseObjectUpdate,
        _ctx: &mut Self::Context,
    ) -> Self::Result {
        // TODO: unimplemented
        //warn!("ImprovedTerseObjectUpdate packet received. Currently unimplemented.")
    }
}

/// Message for handling ObjectUpdateCached packets
///
/// Checks if the cache contains the objets in the objectupdatecached packet.
/// If they are already present, render them. If they aren't, request them from the server.
///
/// # Cause
/// - HandleObjectUpdateCached packet received from UDP socket
///
/// # Effect
/// If objects are not in cache
/// - [`RequestMultipleObjects`] sent to server
///
/// If objects are in cache
/// [`RenderObjectMessage`]
///
/// If only RenderObject JSON is in cache
/// [`GenerateMeshMessage`]
#[derive(Debug, Message)]
#[rtype(result = "()")]
pub struct HandleObjectUpdateCached {
    /// the object update cached packet to handle
    pub object_update_cached: ObjectUpdateCached,
}
impl Handler<HandleObjectUpdateCached> for SessionActor {
    type Result = ();
    fn handle(&mut self, msg: HandleObjectUpdateCached, ctx: &mut Self::Context) {
        let (Some(session), Some(&session_agent_id), Some(&session_id), Some(interaction_actor)) = (
            self.session.as_mut(),
            self.session_context.agent_id.get(),
            self.session_context.session_id.get(),
            self.interaction_actor.as_ref(),
        ) else {
            return;
        };

        let cache = self.cache.clone();
        let interaction_addr = interaction_actor.clone();
        let addr = ctx.address();
        let region_id = session.region_data.region_id.clone();
        let agent_id = session_agent_id;
        let dirs = self.session_context.dirs.clone();
        ctx.spawn(
            async move {
                match object_update_cached(
                    msg.object_update_cached.objects,
                    cache,
                    region_id,
                    &dirs,
                )
                .await
                {
                    Ok(cache_results) => {
                        let mut requests = Vec::new();
                        for cache_result in cache_results {
                            match cache_result {
                                ObjectUpdateAction::Render(data) => {
                                    addr.do_send(RenderObjectMessage(data));
                                }
                                ObjectUpdateAction::GenerateFromRenderObject(data) => {
                                    addr.do_send(GenerateMeshMessage(data));
                                }
                                ObjectUpdateAction::HandleCacheMiss(object) => {
                                    requests.push(object);
                                }
                                _ => {}
                            }
                        }
                        if !requests.is_empty() {
                            interaction_addr.do_send(OutgoingPacket {
                                packet: Packet::new_request_multiple_objects(
                                    RequestMultipleObjects {
                                        session_id,
                                        agent_id,
                                        requests,
                                    },
                                ),
                            });
                        }
                    }
                    Err(e) => {
                        error!("HandleObjectUpdateCached error: {:?}", e)
                    }
                };
            }
            .into_actor(self),
        );
    }
}

/// Helper message to generate mesh from stored RenderObject json
///
/// # Cause
/// [`HandleObjectUpdateCached`]
///
/// # Effect
/// [`RenderObjectMessage`]
#[derive(Debug, Message)]
#[rtype(result = "()")]
pub struct GenerateMeshMessage(pub RenderObjectJSONData);
impl Handler<GenerateMeshMessage> for SessionActor {
    type Result = ();
    fn handle(&mut self, msg: GenerateMeshMessage, ctx: &mut Self::Context) -> Self::Result {
        let cache = self.cache.clone();
        let addr = ctx.address();
        ctx.spawn(
            async move {
                match mesh_from_json(cache, msg.0).await {
                    Ok(action) => {
                        if let ObjectUpdateAction::Render(action) = action {
                            let Some(mesh_path) = action.mesh_path.clone() else {
                                error!("Generated mesh has no mesh path");
                                return;
                            };

                            addr.do_send(RenderObjectMessage(action));
                        }
                    }
                    Err(e) => {
                        error!("GenerateMeshMessage error: {:?}", e)
                    }
                }
            }
            .into_actor(self),
        );
    }
}

/// Message for rendering objects to the UI
///
/// This contains specialized download wait logic, to sleep on downloading meshes until they are
/// ready to render.
///
/// # Cause
/// - [`GenerateMeshMessage`]
/// - [`ParametricPrimObjectUpdate`]
/// - [`SculptObjectUpdate`]
/// - [`HandleObjectUpdateCached`]
/// - [`GenerateMeshMessage`]
/// - [`RenderBlankMeshMessage`]
///
/// # Effect
/// [`MeshUpdate`]
#[derive(Debug, Message)]
#[rtype(result = "()")]
pub struct RenderObjectMessage(RenderMeshData);
impl Handler<RenderObjectMessage> for SessionActor {
    type Result = ();
    fn handle(&mut self, msg: RenderObjectMessage, _ctx: &mut Self::Context) -> Self::Result {
        let msg = msg.0;
        let Some(interaction_actor) = self.interaction_actor.as_ref() else {
            return;
        };

        let Some(mesh_path) = msg.mesh_path else {
            error!("No mesh path available for object {}", msg.object.full_id);
            return;
        };

        let (position, rotation) = if msg.object.parent_id.is_none_or(|id| id == 0) {
            (
                COORDINATE_CONVERSION.mul_vec3(msg.object.position),
                COORDINATE_CONVERSION * msg.object.rotation,
            )
        } else {
            (msg.object.position, msg.object.rotation)
        };

        info!("Rendering object {:?}", msg.asset_id);

        interaction_actor.do_send(SendUIMessage {
            ui_message: UIMessage::new_mesh_update(MeshUpdate {
                position,
                scale: msg.object.scale,
                rotation,
                parent: msg.object.parent_id,
                scene_id: Some(msg.object.local_id),
                path: mesh_path,
                mesh_type: MeshType::Object,
                level_of_detail: msg.level_of_detail,
                full_id: Some(msg.object.full_id),
            }),
        });
    }
}

/// Message used for sending a blank GLTF to the UI to render.
///
/// this prevents parents from having orphaned children if their downloads fail.
/// Because of the parenting system in open metaverse applications, if the parent fails to download
/// in, the children still know where they are supposed to go. This tells the UI to create an object
/// with no visible mesh to ensure parenting stays consistent even with failed objects.
///
/// # Causes
/// [`DownloadMeshObject`]
/// [`ParametricPrimObjectUpdate`]
/// [`SculptObjectUpdate`]
#[derive(Debug, Message)]
#[rtype(result = "()")]
struct RenderBlankMeshMessage {
    /// base dir of the session. usually ~/.local/share/benthic
    dirs: BenthicDirs,
    /// ID of the object that failed
    asset_id: Uuid,
    /// common instance information such as location, scale, etc.
    object: ObjectInstanceInfo,

    avatar_attachment: Option<AvatarAttachment>,
}
impl Handler<RenderBlankMeshMessage> for SessionActor {
    type Result = ();
    fn handle(&mut self, msg: RenderBlankMeshMessage, ctx: &mut Self::Context) -> Self::Result {
        if let Some(_attachment_info) = msg.avatar_attachment {
            return;
        }

        let base_dir = match msg.dirs.ensure_empty_object_dir() {
            Ok(path) => path,
            Err(e) => {
                error!("Failed to create empty object dir: {e}");
                return;
            }
        };
        ctx.address().do_send(RenderObjectMessage(RenderMeshData {
            mesh_path: Some(no_geometry_mesh_path()),
            base_dir,
            asset_id: msg.asset_id,
            object: msg.object,
            retry_count: 0,
            download: None,
            level_of_detail: LodTier::High,
        }));
    }
}

async fn cache_object_update(
    cache: &ObjectCache,
    object: CachedObjectUpdateType,
    dirs: &BenthicDirs,
) -> Result<(), InventoryError> {
    let object_info = object.object_info().clone();
    let crc = object.crc();
    let region_id = object.region_id().to_owned();
    let object_type = object.object_type();

    // Use the asset ID as the directory key.
    let asset_id = match &object {
        CachedObjectUpdateType::Mesh(update) => update.sculpt_id,
        CachedObjectUpdateType::Sculpt(update) => update.data.texture_id,
        CachedObjectUpdateType::Prim(update) => update.object_info.full_id,
    };

    let asset_id = ObjectId(asset_id);

    dirs.ensure_object_updates_dir()?;

    let path = dirs.object_update_json(asset_id);

    let json = serde_json::to_string_pretty(&object)?;
    tokio::fs::write(&path, json).await?;

    cache
        .update(object_info, crc, region_id, object_type, path)
        .await?;

    Ok(())
}

async fn try_attach_to_avatar(
    cache: &ObjectCache,
    parent_id: u32,
    update: &CachedObjectUpdateType,
    avatars: &HashMap<Uuid, Avatar>,
) -> Option<AvatarAttachment> {
    // Hop 1: Parent is an avatar.
    match cache.get_avatar_agent_id(parent_id).await {
        Ok(agent_id) if avatars.contains_key(&agent_id) => {
            return Some(AvatarAttachment {
                agent_id,
                attachment: AttachmentData {
                    position: update.position(),
                    rotation: update.rotation(),
                    scale: update.scale(),
                    attach_point: update.attach_point(),
                },
            });
        }
        _ => {}
    }

    // Hop 2: Grandparent is an avatar.
    let grandparent_id = match cache.get_parent(parent_id).await {
        Ok(Some(id)) => id,
        _ => return None,
    };

    let agent_id = match cache.get_avatar_agent_id(grandparent_id).await {
        Ok(id) if avatars.contains_key(&id) => id,
        _ => return None,
    };

    let attach_point = match cache.get_update(parent_id).await {
        Ok(path) => match tokio::fs::read(&path).await {
            Ok(bytes) => match serde_json::from_slice::<CachedObjectUpdateType>(&bytes) {
                Ok(parent_update) => parent_update.attach_point(),
                Err(_) => update.attach_point(),
            },
            Err(_) => update.attach_point(),
        },
        Err(_) => update.attach_point(),
    };

    Some(AvatarAttachment {
        agent_id,
        attachment: AttachmentData {
            position: update.position(),
            rotation: update.rotation(),
            scale: update.scale(),
            attach_point,
        },
    })
}

/// Message used for retrieving orphaned objects from the UI.
///
/// TODO: currently this does not work as intended.
/// this is gets orphaned objects from the UI and then re-schedules them for handling
///
/// # Cause
/// - [OrphanedObject] packet comes in from the UI
#[derive(Debug, Message)]
#[rtype(result = "()")]
pub struct HandleOrphanedObject(pub OrphanedObject);
impl Handler<HandleOrphanedObject> for SessionActor {
    type Result = ();

    fn handle(&mut self, msg: HandleOrphanedObject, ctx: &mut Self::Context) {
        let Some(session) = self.session.as_ref() else {
            return;
        };

        let cache = self.cache.clone();
        let avatars = session.avatars.clone();
        let addr = ctx.address();

        ctx.spawn(
            async move {
                let orphan_id = msg.0.local_id;
                let parent_id = msg.0.parent_id;

                let Ok(update_path) = cache.object.get_update(orphan_id).await else {
                    warn!("Orphan {orphan_id}: failed to retrieve cached update");
                    return;
                };

                let update_bytes = match tokio::fs::read(&update_path).await {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        warn!("Orphan {orphan_id}: failed to read cached update: {err}");
                        return;
                    }
                };

                let update = match serde_json::from_slice::<CachedObjectUpdateType>(&update_bytes) {
                    Ok(update) => update,
                    Err(err) => {
                        warn!("Orphan {orphan_id}: failed to deserialize: {err}");
                        return;
                    }
                };

                let Some(attachment) =
                    try_attach_to_avatar(&cache.object, parent_id, &update, &avatars).await
                else {
                    // TODO: Handle non-avatar orphan.
                    return;
                };

                reschedule_orphan(&addr, orphan_id, update, attachment);
            }
            .into_actor(self),
        );
    }
}

fn reschedule_orphan(
    addr: &Addr<SessionActor>,
    orphan_id: u32,
    update: CachedObjectUpdateType,
    attachment: AvatarAttachment,
) {
    match update {
        CachedObjectUpdateType::Mesh(mut u) => {
            u.avatar_attachment = Some(attachment);
            addr.do_send(MeshObjectUpdate(u));
        }
        CachedObjectUpdateType::Sculpt(mut u) => {
            u.avatar_attachment = Some(attachment);
            addr.do_send(SculptObjectUpdate(u));
        }
        CachedObjectUpdateType::Prim(mut u) => {
            u.avatar_attachment = Some(attachment);
            addr.do_send(ParametricPrimObjectUpdate(u));
        }
    }
    println!("Rescheduled orphan {orphan_id}");
}
