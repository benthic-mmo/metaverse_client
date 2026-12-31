use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

use crate::messages::ui_protocol::UIMessage;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct TextureUpdate {
    pub texture_id: Uuid,
    pub path: PathBuf,
    pub level: u8,
}

impl UIMessage {
    /// creates a new MeshUpdate message
    pub fn new_texture_update(data: TextureUpdate) -> Self {
        UIMessage::TextureUpdate(data)
    }
}
