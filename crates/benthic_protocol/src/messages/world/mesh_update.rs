use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

use crate::{messages::ui_protocol::UIMessage, session::types::LodTier};

/// this is the struct for sending mesh updates from the core to the UI.
/// the path is the path to the generated gltf file, and the position is where to place it in the
/// world.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct MeshUpdate {
    /// path to the generated gtlf file that contains the mesh
    pub path: PathBuf,
    /// Scale of the mesh
    pub scale: Vec3,
    /// rotation of the mesh
    pub rotation: Quat,
    /// Local ID of the mesh's parent
    pub parent: Option<u32>,
    /// scene-local ID of the object
    pub scene_id: Option<u32>,
    /// Where to render the mesh
    pub position: Vec3,
    /// The type of mesh getting rendered. Land, Object, Avatar, etc.
    pub mesh_type: MeshType,

    pub level_of_detail: LodTier,
    /// ID of the mesh. For agents, this will be the AgentID.
    pub full_id: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
/// Type of mesh the UI is rendering.
pub enum MeshType {
    /// Land type
    Land,
    /// Avatar type
    #[default]
    Avatar,
    /// Object type
    Object,
}

impl UIMessage {
    /// creates a new MeshUpdate message
    pub fn new_mesh_update(data: MeshUpdate) -> Self {
        UIMessage::MeshUpdate(data)
    }
}
