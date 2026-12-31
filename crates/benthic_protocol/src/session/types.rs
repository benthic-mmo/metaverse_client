use glam::{U16Vec2, Vec2};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::PathBuf, sync::OnceLock};
use strum_macros::Display;
use uuid::Uuid;

use crate::session::storage::BenthicDirs;

/// Global static context used by the whole core.
/// OnceLock is used since it should not change after it is set, and once it is set it should be
/// assumed to exist.
#[derive(Debug, Clone)]
pub struct SessionContext {
    /// ID of the session, retrieved from LoginResponse
    pub session_id: OnceLock<Uuid>,
    /// ID of the current session's agent ID, retrieved from the LoginResponse
    pub agent_id: OnceLock<Uuid>,
    /// Address of the server
    pub address: OnceLock<String>,
    /// URL to retrieve capabilities from
    pub seed_capability_url: OnceLock<String>,
    /// root of the benthic share dir.
    /// Used by the project to determine the base directory for written files.
    /// useful for creating mock sessions when testing.
    pub dirs: BenthicDirs,
}
impl SessionContext {
    /// Create a new SessionContext, using the provided BenthicDirs object
    pub fn new(dirs: BenthicDirs) -> Self {
        Self {
            session_id: OnceLock::new(),
            agent_id: OnceLock::new(),
            address: OnceLock::new(),
            seed_capability_url: OnceLock::new(),
            dirs,
        }
    }
}

/// Struct for the current user's session.
///
/// This includes all data that will be used throughout the session, and much of it is populated by
/// the LoginResponse packet. This sets the active session for the Mailbox.
#[derive(Debug)]

pub struct Session<Capability, Avatar, Land, Inventory> {
    /// The local IP that the login is sent from. This is stored to ensure the IP of the
    /// UseCircuitCode packet is sent from the same IP as the login, to prevent server errors.
    pub local_ip: std::net::IpAddr,
    /// The HashMap for storing capability URLs
    pub capability_urls: HashMap<Capability, String>,
    /// inventory details retrieved from initial login
    pub inventory_data: InventoryData,
    /// The environment cache. Contains things for handling and generating the environment.
    pub environment_cache: EnvironmentCache<Land>,
    /// The agent list. Contains information about the appearances of all loaded agents
    pub avatars: HashMap<Uuid, Avatar>,
    /// data about the region the user is currently in
    pub region_data: RegionData,
    /// the connection to the inventory sqlite DB
    /// this stores folder data and inventory metadata
    pub inventory: Inventory,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
)]
pub enum LodTier {
    #[default]
    Lowest,
    Low,
    Medium,
    High,
}
impl LodTier {
    /// The LLSD map key for this tier in the mesh header.
    pub fn header_key(self) -> &'static str {
        match self {
            LodTier::Lowest => "lowest_lod",
            LodTier::Low => "low_lod",
            LodTier::Medium => "medium_lod",
            LodTier::High => "high_lod",
        }
    }

    /// All tiers, ordered lowest-priority tier first.
    pub const ALL: [LodTier; 4] = [
        LodTier::Lowest,
        LodTier::Low,
        LodTier::Medium,
        LodTier::High,
    ];

    /// This is used for determining priority in the download queue
    pub fn weight(self) -> u32 {
        match self {
            LodTier::Lowest => 4,
            LodTier::Low => 3,
            LodTier::Medium => 2,
            LodTier::High => 1,
        }
    }
}
/// Key type for asset downloads.
/// this contains both the type of the download, and the asset ID of the requested download.
#[derive(Debug, Clone, Hash, PartialEq, Eq, Display)]
pub enum AssetKey {
    /// The download is of type Texture, used for sculpt textures
    Texture(Uuid),
    /// the download is of type Material, used for PBR materials
    Material(Uuid),

    SculptTexture(Uuid),

    TextureDiscardLevel(Uuid, u8, u8),

    MeshManifest(Uuid),
    MeshLod(Uuid, LodTier, BlockSpan),
    MeshSkin(Uuid, BlockSpan),
}
impl AssetKey {
    pub fn weight(&self) -> u32 {
        match self {
            AssetKey::MeshManifest(_) => 10_000,
            AssetKey::MeshSkin(_, _) => 9_000,
            AssetKey::SculptTexture(_) => 100,
            AssetKey::TextureDiscardLevel(_, level, total_levels) => {
                let total = (*total_levels).max(1) as u32;
                let l = (*level as u32).min(total);
                let span = 60_u32;
                let weight = 80 - (l * span) / total;
                weight.max(20)
            }
            AssetKey::MeshLod(_, LodTier::Lowest, _) => 100,
            AssetKey::MeshLod(_, LodTier::Low, _) => 70,
            AssetKey::MeshLod(_, LodTier::Medium, _) => 40,
            AssetKey::MeshLod(_, LodTier::High, _) => 10,
            AssetKey::Texture(_) => 25,
            AssetKey::Material(_) => 5,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Hash, Eq, PartialEq)]
pub struct BlockSpan {
    pub offset: usize,
    pub size: usize,
}
impl BlockSpan {
    pub fn absolute_range(&self) -> (usize, usize) {
        (self.offset, self.size)
    }
    pub fn header_value(&self) -> Option<String> {
        if self.size == 0 {
            return None;
        }
        Some(format!(
            "bytes={}-{}",
            self.offset,
            self.offset + self.size - 1
        ))
    }
    pub fn slice<'a>(&self, body: &'a [u8]) -> &'a [u8] {
        let start = self.offset.min(body.len());
        let end = (self.offset + self.size).min(body.len());
        &body[start..end]
    }
}

/// State of an object in the download queue.
/// It can either be downloading, complete, or failed.
#[derive(Clone, Debug)]
pub enum DownloadState {
    /// Object is still downloading
    Downloading,
    /// Object has downloaded. Contains the PathBuf of the file's location on disk.
    Complete(PathBuf),
    /// Object has failed to download.
    Failed(String),
}

/// Information about the current region the user is in
#[derive(Debug, Default)]
pub struct RegionData {
    /// The region global height of the water. This is used to render a flat plane of water over
    /// the entire region.
    pub water_height: f32,
    /// The time elapsed since there was an update for the region's time
    pub last_time_update: u64,
    /// Coordinates of the region in the world. Region x and region y from the login response.
    pub region_coordinates: Vec2,
    /// ID of the region. This is a combination of the sim IP and port.
    pub region_id: String,
}

/// The state of the Mailbox, if it is running, starting, stopping or stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerState {
    /// The mailbox starts in the Starting state
    Starting,
    /// The mailbox is running
    Running,
    /// The mailbox is preparing to stop
    Stopping,
    /// the mailbox is stopped
    Stopped,
}

/// Contains information about the Inventory
#[derive(Debug)]
pub struct InventoryData {
    /// The root of the inventory, received from the LoginResponse. This is a vector of the base
    /// UUIDs that will be used to create the root of the inventory tree using a
    /// FetchInventoryDescendents2 call.
    pub inventory_root: Uuid,
    /// The UUID of the owner of the inventory lib. Used to create the FetchLibDescendents2 call.
    pub inventory_lib_owner: Uuid,
    /// boolean to signify the inventory has successfully loaded and is ready for use.
    pub inventory_init: bool,
    /// UUID of the current outfit root. Used to request current outfit.
    pub current_outfit_root: Uuid,
    /// Bool to gate if the avatar's current outfit has loaded and if the avatar is ready to render.
    pub current_outfit_init: bool,
}

/// Contains the patch queue and patch cache.
#[derive(Debug)]
pub struct EnvironmentCache<Land> {
    /// contains unprocessed patches that are yet to have their dependencies met.
    /// The dependencies are the required patches that live on their three corners.
    /// if the north, east and diagonal patches have not loaded in yet, they will remain in
    /// the patch queue until they come in.
    pub patch_queue: HashMap<U16Vec2, Land>,
    /// All of the patches that been received this session.
    pub patch_cache: HashMap<U16Vec2, Land>,
}
