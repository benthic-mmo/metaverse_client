use crate::messages::ui_protocol::UIResponse;
use serde::{Deserialize, Serialize};

/// A UI message for informing the core of an orphaned object for reprocessing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrphanedObject {
    /// The scene-local ID of the object
    pub local_id: u32,
    /// The parent ID the object is searching for
    pub parent_id: u32,
}

impl UIResponse {
    /// allow sending orphaned objects back to the core for reprocessing
    pub fn new_orphaned_object(data: OrphanedObject) -> Self {
        UIResponse::OrphanedObject(data)
    }
}
