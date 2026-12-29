use crate::errors::ObjectUpdateError;
use benthic_protocol::{
    avatar::{
        skeleton::Skeleton,
        types::{AttachPoint, AttachmentData},
    },
    objects::types::{ObjectInstanceInfo, TextureAnimation},
    session::{
        storage::{BenthicDirs, ObjectId},
        types::{DownloadState, LodTier},
    },
};
use glam::Vec3;
use log::warn;
use metaverse_messages::{
    udp::object::{
        object_update::{MaterialsData, SculptData},
        object_update_cached::CachedObjectData,
        request_multiple_objects::CacheMissType,
    },
    utils::{object_types::ObjectType, path::PrimPath, texture_entry::TextureEntries},
};
use metaverse_store::initialize_sqlite::Cache;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::sync::watch::{self};
use uuid::Uuid;

/// Data required to render an object attached to an avatar
///
///
#[derive(Debug, Clone)]
pub struct AvatarObjectData {
    /// JSON path to the object information cached on-disk
    pub json_path: PathBuf,
    /// Asset ID of the object
    pub asset_id: Uuid,
    /// Agent ID it is attached to
    pub agent_id: Uuid,
    /// Common metadata containing parent ID, transforms, etc.
    pub object_info: ObjectInstanceInfo,
    /// Skeleton information contained within the object
    pub skeleton_update: Option<Skeleton>,
}

/// Data required to render a mesh for an instance of an object
///
/// RenderMeshData objects are special in that they can wait until the mesh is finished downloading
/// before rendering.
/// This is different from parametric prims and sculpts, since mesh downloads can take much longer
/// than texture downloads, and parametric prims come on the wire with all the information required.
#[derive(Debug)]
pub struct RenderMeshData {
    /// Common metadata containing parent ID, transforms, etc.
    pub object: ObjectInstanceInfo,
    /// path to the actual mesh file on disk
    pub mesh_path: Option<PathBuf>,
    /// directory containing the mesh file data
    pub base_dir: PathBuf,
    /// UUID of the mesh asset
    pub asset_id: Uuid,
    /// Number of downlod attempts made so far
    pub retry_count: u32,
    pub level_of_detail: LodTier,
    /// Receiver for the asset's download state, if it is in progress.
    pub download: Option<Vec<watch::Receiver<DownloadState>>>,
}

/// Information required to render an instance of an object from its RenderObject JSON on disk.
/// TODO: this may be removed in later versions.
#[derive(Debug)]
pub struct RenderObjectJSONData {
    /// Common metadata containing parent ID, transforms, etc.
    pub object: ObjectInstanceInfo,
    /// JSON path to the render object
    pub json_path: PathBuf,
    /// Directory containing the render object data
    pub base_dir: PathBuf,
    /// UUID of the render object
    pub asset_id: Uuid,
}

/// Actions that can result from handling an object update packet
pub enum ObjectUpdateAction {
    /// Download a mesh object and all of its associated textures and materials
    DownloadMesh(MeshObjectData),
    /// Render an object directly using its on-disk gltf representation
    Render(RenderMeshData),
    /// Generate mesh data from cached render object json
    /// TODO: this may be removed later
    GenerateFromRenderObject(RenderObjectJSONData),
    /// Handle an object not in the cache
    HandleCacheMiss((CacheMissType, u32)),
    /// Handle an object update that contains avatar data
    AvatarObject(AvatarObjectData),
}

/// Handles object update cached.
///
/// On success, this returns a
/// [`ObjectUpdateAction::Render`] if the object is already cached, an
/// [`ObjectUpdateAction::GenerateFromRenderObject`] if only the render object JSON is cached
/// [`ObjectUpdateAction::HandleCacheMiss`] if the object is not present in the cache.
///
/// # Parameters
/// - `objects`: Parsed objects to check the cache for
/// - `cache`: Session's cache data that contains a connection with the sqlite db
/// - `region_id`: ID of the user's current region
/// - `out_dir`: object's root dir for storing generated gltf and json.
///
/// # Errors
/// - Returns [`ObjectUpdateError`] on directories failing to create.
///
/// # Side Effects
/// [Storage: Filesystem]
pub async fn object_update_cached(
    objects: Vec<CachedObjectData>,
    cache: Cache,
    region_id: String,
    dirs: &BenthicDirs,
) -> Result<Vec<ObjectUpdateAction>, ObjectUpdateError> {
    let mut cache_results = Vec::new();
    for object in objects {
        match cache
            .object
            .check_cache(object.id, object.crc, region_id.clone())
            .await
        {
            Ok((asset_id, json_path, _glb, generator_object)) => {
                let base_dir = dirs.ensure_object_dir(ObjectId(asset_id))?;

                let mut any_tier = false;
                for tier in LodTier::ALL {
                    let gltf = dirs.object_lod_gltf(ObjectId(asset_id), tier);
                    if tokio::fs::try_exists(&gltf).await.unwrap_or(false) {
                        any_tier = true;
                        cache_results.push(ObjectUpdateAction::Render(RenderMeshData {
                            mesh_path: Some(gltf),
                            base_dir: base_dir.clone(),
                            asset_id,
                            object: generator_object.clone(),
                            retry_count: 0,
                            download: None,
                            level_of_detail: tier,
                        }));
                    }
                }

                if !any_tier {
                    warn!(
                        "No LOD glTFs found for {:?}; regenerating from JSON",
                        asset_id
                    );
                    cache_results.push(ObjectUpdateAction::GenerateFromRenderObject(
                        RenderObjectJSONData {
                            json_path,
                            base_dir,
                            asset_id,
                            object: generator_object,
                        },
                    ));
                }
            }
            Err(_) => {
                cache_results.push(ObjectUpdateAction::HandleCacheMiss((
                    CacheMissType::Normal,
                    object.id,
                )));
            }
        };
    }
    Ok(cache_results)
}

/// Creates a common interface for retrieving data from object udates
pub trait UpdateData: Serialize {
    /// Retrieve the common object metadata
    fn object_info(&self) -> &ObjectInstanceInfo;
    /// Retrieve the crc of the object
    fn crc(&self) -> u32;
    /// Retrieve the reigon ID the object belongs to
    fn region_id(&self) -> &str;
    /// Retrieve the type of the object
    fn object_type(&self) -> ObjectType;
    /// Retrieve which avatar attach point the object is attached to
    fn attach_point(&self) -> AttachPoint;
    /// Retrieve the object's attachment-specific data
    fn avatar_attachment(&self) -> Option<&AvatarAttachment>;
    /// helper for retrieving an update's position
    fn position(&self) -> Vec3 {
        self.object_info().position
    }
    /// Helper for retrieivng an object's rotation
    fn rotation(&self) -> glam::Quat {
        self.object_info().rotation
    }
    /// Helper for retrieving an object's scale
    fn scale(&self) -> Vec3 {
        self.object_info().scale
    }
}

/// Information required to render a mesh object.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MeshObjectData {
    /// Common metadata containing parent ID, transforms, etc.
    pub object_info: ObjectInstanceInfo,
    /// Type required to retrieve full data from the capability endpoint.
    pub object_type: ObjectType,
    /// Object's texture data.
    pub texture: Option<TextureEntries>,
    /// ID of the mesh/sculpt asset.
    pub sculpt_id: Uuid,
    /// CRC to enable cache invalidation.
    pub crc: u32,
    /// Region ID where the mesh belongs
    pub region_id: String,
    /// Information about texture animations
    pub texture_animation: Option<TextureAnimation>,
    /// Number of times this object has failed to download
    pub retry_count: u32,
    /// Data for an object's PBR materials
    pub pbr_materials: Option<MaterialsData>,
    /// Information for how the object is attached to an avatar
    pub avatar_attachment: Option<AvatarAttachment>,
    /// Attachment point that the object is attached to on an avatar
    pub attach_point: AttachPoint,
}

/// Data object for rendering parametric prims
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ParametricPrimData {
    /// Common values for object's instance
    pub object_info: ObjectInstanceInfo,
    /// per-face texture data
    pub texture: Option<TextureEntries>,
    /// Texture animation data
    pub texture_animation: Option<TextureAnimation>,
    /// Path data for drawing the parametric prim's path
    pub path_data: PrimPath,
    /// How many times this object has been retried
    pub retry_count: u32,
    /// Data for an object's PBR materials
    pub pbr_materials: Option<MaterialsData>,
    /// Information for how the object is attached to an avatar
    pub avatar_attachment: Option<AvatarAttachment>,
    /// Attachment point that the object is attached to on an avatar
    pub attach_point: AttachPoint,
}

/// Data object for rendering sculpt objects
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SculptObjectData {
    /// Common values for the object's instance
    pub object_info: ObjectInstanceInfo,
    /// data for building the sculpt object
    pub data: SculptData,
    /// per-face texture data
    pub texture: Option<TextureEntries>,
    /// texture animation data
    pub texture_animation: Option<TextureAnimation>,
    /// crc of the sculpt for cache invalidation
    pub crc: u32,
    /// region id where the sculpt was downloaded
    pub region_id: String,
    /// how many times this object has been retried
    pub retry_count: u32,
    /// Data for an object's PBR materials
    pub pbr_materials: Option<MaterialsData>,
    /// Information for how the object is attached to an avatar
    pub avatar_attachment: Option<AvatarAttachment>,
    /// Attachment point that the object is attached to on an avatar
    pub attach_point: AttachPoint,
}

/// Attachment information for how the object is attached to an avatar
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AvatarAttachment {
    /// The agent ID the object is attached to
    pub agent_id: Uuid,
    /// The information for how the object is attached
    pub attachment: AttachmentData,
}

/// Enum to differentiate mesh, sculpt and prim Cached object update types
/// this is used for re-handing orphanded objects, and ensuring non-user avatar objects get properly
/// attached.
///
/// TODO: this sucks. This needs refactoring badly
#[derive(Debug, Serialize, Deserialize)]
pub enum CachedObjectUpdateType {
    /// The cached object is a Mesh
    Mesh(MeshObjectData),
    /// The cached object is a Sculpt  
    Sculpt(SculptObjectData),
    /// The cached object is a parametric prim
    Prim(ParametricPrimData),
}

impl CachedObjectUpdateType {
    /// Retrieves the attachment point of the object
    pub fn attach_point(&self) -> AttachPoint {
        match self {
            Self::Mesh(u) => u.attach_point,
            Self::Sculpt(u) => u.attach_point,
            Self::Prim(u) => u.attach_point,
        }
    }
    /// Retrieves the position of the object
    pub fn position(&self) -> Vec3 {
        match self {
            Self::Mesh(update) => update.object_info.position,
            Self::Sculpt(update) => update.object_info.position,
            Self::Prim(update) => update.object_info.position,
        }
    }
    /// Retrieves the rotation of the object
    pub fn rotation(&self) -> glam::Quat {
        match self {
            Self::Mesh(update) => update.object_info.rotation,
            Self::Sculpt(update) => update.object_info.rotation,
            Self::Prim(update) => update.object_info.rotation,
        }
    }

    /// Retrieves the scale of the object
    pub fn scale(&self) -> Vec3 {
        match self {
            Self::Mesh(update) => update.object_info.scale,
            Self::Sculpt(update) => update.object_info.scale,
            Self::Prim(update) => update.object_info.scale,
        }
    }

    /// Retrieves the common object info of the object
    pub fn object_info(&self) -> &ObjectInstanceInfo {
        match self {
            Self::Mesh(update) => &update.object_info,
            Self::Sculpt(update) => &update.object_info,
            Self::Prim(update) => &update.object_info,
        }
    }

    /// Retrieves the CRC of the object
    pub fn crc(&self) -> u32 {
        match self {
            Self::Mesh(update) => update.crc,
            Self::Sculpt(_update) => 0,
            Self::Prim(_update) => 0,
        }
    }

    /// Retrieves the region_id of the object
    pub fn region_id(&self) -> String {
        match self {
            Self::Mesh(update) => update.region_id.clone(),
            Self::Sculpt(update) => update.region_id.clone(),
            Self::Prim(_update) => "".to_string(),
        }
    }

    /// Retrieves the type of the object.
    /// for meshes these are the object type, but for sculpts and prims they are just Prims
    pub fn object_type(&self) -> ObjectType {
        match self {
            Self::Mesh(update) => update.object_type,
            Self::Sculpt(_update) => ObjectType::Prim,
            Self::Prim(_update) => ObjectType::Prim,
        }
    }
}
