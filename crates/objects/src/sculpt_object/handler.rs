use super::{finalize::finalize_sculpt_object, geometry::build_sculpt_geometry};
use crate::{
    errors::ObjectUpdateError,
    object_updates::{ObjectUpdateAction, RenderMeshData, SculptObjectData},
};
use benthic_protocol::session::storage::{BenthicDirs, ObjectId, cache_enabled};
use metaverse_mesh::mesh::generate::generate_object_mesh;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// Creates a sculpt object from the sculpt data taken from an object update
///
/// This fully converts raw sculpt object data to a mesh file that can be sent to the UI.
///
/// # Parameters
/// - `out_dir`: The base dir for the mesh's GLTF and JSON data
/// - `texture_path`: the path on disk to the sculpt object's sculpt texture
/// - `object`: Data required for building a sculpt object
/// - `texture_paths`: a HashMap keyed to the face with a path to each texture on disk
///
/// # Errors
/// Returns an [`ObjectUpdateError`] if generation fails
///
/// # Side Effects
/// [Storage: Filesystem
pub async fn handle_sculpt_object(
    dirs: &BenthicDirs,
    texture_path: &Path,
    object: &SculptObjectData,
    texture_paths: HashMap<u32, PathBuf>,
    material_paths: HashMap<u32, PathBuf>,
    asset_id: Uuid,
) -> Result<Vec<ObjectUpdateAction>, ObjectUpdateError> {
    let sculpt = ObjectId(object.data.texture_id);
    let base_dir = dirs.ensure_object_dir(sculpt)?;
    let json_path = dirs.object_json(sculpt);
    let gltf_path = dirs.object_high_gltf(sculpt);

    if !gltf_path.exists() || !cache_enabled() {
        if !json_path.exists() || !cache_enabled() {
            let image = image::open(texture_path)?.into_rgb8();

            let geometry = build_sculpt_geometry(
                &image,
                &object.data.sculpt_type,
                object.data.mirror,
                object.data.invert,
            )?;

            let render_object =
                finalize_sculpt_object(object, &texture_paths, &material_paths, geometry, asset_id);

            std::fs::write(&json_path, serde_json::to_vec_pretty(&render_object)?)?;
        }

        generate_object_mesh(&json_path, &gltf_path)?;
    }

    Ok(vec![ObjectUpdateAction::Render(RenderMeshData {
        mesh_path: Some(gltf_path),
        asset_id,
        base_dir,
        object: object.object_info.clone(),
        download: None,
        retry_count: 0,
    })])
}

/// TODO: Handle avatar objects that are Sculpts
pub async fn _handle_sculpt_avatar_object() {}
