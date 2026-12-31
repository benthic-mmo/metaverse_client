use crate::{errors::ProtocolSessionError, session::types::LodTier};
use serde::Serialize;
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

/// The global variable for setting the state of the cache.
/// This is used to prevent storing objects to disk.
pub static CACHE_ENABLED: AtomicBool = AtomicBool::new(true);
/// Enable caching objects on disk
pub fn cache_enabled() -> bool {
    CACHE_ENABLED.load(Ordering::Relaxed)
}
/// Disable caching objects on disk
pub fn set_cache_enabled(enabled: bool) {
    CACHE_ENABLED.store(enabled, Ordering::Relaxed);
}

/// A simple wrapper for UUID to ensure that AgentIDs do not get passed where ObjectIDs should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct AgentId(pub Uuid);

/// A simple wrapper for UUID to ensure that ObjectIDs do not get passed where AgentIDs should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct ObjectId(pub Uuid);

/// A struct defining all of the directories for Benthic's on-disk storage
#[derive(Debug, Clone)]
pub struct BenthicDirs {
    /// The root of Benthic's storage. Usually found in ~/.local/share/benthic
    root: PathBuf,
}

impl BenthicDirs {
    /// Create a new directory root with the provided path
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Retrieve the root path
    /// On disk: `~/.local/share/benthic`
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Retrieve the path to the cached agent data
    /// On disk: `~/.local/share/benthic/Avatars`
    pub fn agents_root(&self) -> PathBuf {
        self.root.join("Avatars")
    }

    /// Retrieve the path to the cached object data
    /// On disk: `~/.local/share/benthic/Objects`
    pub fn objects_root(&self) -> PathBuf {
        self.root.join("Objects")
    }

    /// Retrieve the path to the cached object update data
    /// On disk: `~/.local/share/benthic/ObjectUpdates`
    pub fn object_updates_root(&self) -> PathBuf {
        self.root.join("ObjectUpdates")
    }

    /// Retrieve the path to the cached texture data
    /// On disk: `~/.local/share/benthic/Textures`
    pub fn textures_root(&self) -> PathBuf {
        self.root.join("Textures")
    }

    pub fn sculpt_textures_root(&self) -> PathBuf {
        self.root.join("SculptTextures")
    }

    /// Retrieve the path to the cached material data
    /// On disk: `~/.local/share/benthic/Materials`
    pub fn materials_root(&self) -> PathBuf {
        self.root.join("Materials")
    }

    /// Retrieve the path to the cached animation data
    /// On disk: `~/.local/share/benthic/Animations`
    pub fn animations_root(&self) -> PathBuf {
        self.root.join("Animations")
    }

    /// Retrieve the path to the cached land data
    /// On disk: `~/.local/share/benthic/Land`
    pub fn land_root(&self) -> PathBuf {
        self.root.join("Land")
    }

    /// Retrieve the path to the agent data, using the provided agent ID
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>`
    pub fn agent_dir(&self, agent: AgentId) -> PathBuf {
        self.agents_root().join(agent.0.to_string())
    }

    /// Ensure the agent dir exists, using the provided agent ID
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>`
    pub fn ensure_agent_dir(&self, agent: AgentId) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.agent_dir(agent);
        ensure_dir(&dir)?;
        Ok(dir)
    }

    /// Generic path builder for files within the agent cache
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>/<object_id>.<ext>`
    pub fn agent_object_file(&self, agent: AgentId, object: ObjectId, ext: &str) -> PathBuf {
        self.agent_dir(agent).join(format!("{}.{ext}", object.0))
    }

    /// The object xml. This is retrieved only for user data where SceneObjects are
    /// retrieved as XML
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>/<object_id>.xml`
    pub fn agent_object_xml(&self, agent: AgentId, object: ObjectId) -> PathBuf {
        self.agent_object_file(agent, object, "xml")
    }

    /// The agent object json. This is the JSON for individual objects within the agent outfit
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>/<object_id>.json`
    pub fn agent_object_json(&self, agent: AgentId, object: ObjectId) -> PathBuf {
        self.agent_object_file(agent, object, "json")
    }

    /// The agent object's generated GLTF file
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>/<object_id>.gltf`
    pub fn agent_object_gltf(&self, agent: AgentId, object: ObjectId) -> PathBuf {
        self.agent_object_file(agent, object, "gltf")
    }

    pub fn agent_object_lod_gltf(
        &self,
        agent: AgentId,
        object: ObjectId,
        tier: LodTier,
    ) -> PathBuf {
        let tier_key = match tier {
            LodTier::Lowest => "lowest",
            LodTier::Low => "low",
            LodTier::Medium => "medium",
            LodTier::High => "high",
        };
        self.agent_object_file(agent, object, &format!("{tier_key}.gltf"))
    }

    /// The agent's finalized gltf. This is the fully baked avatar.
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>/<agent_id>_high.gltf`
    pub fn agent_high_gltf(&self, agent: AgentId) -> PathBuf {
        let id = agent.0;
        self.agent_dir(agent).join(format!("{id}_high.gltf"))
    }

    /// The agent's finalized JSON, containing links to all of its constituent parts
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>/<agent_id>_finalized.json`
    pub fn agent_finalized_json(&self, agent: AgentId) -> PathBuf {
        let id = agent.0;
        self.agent_dir(agent).join(format!("{id}_finalized.json"))
    }

    /// The agent's avatar object json
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>/<agent_id>_avatar_object.json`
    pub fn agent_avatar_object_json(&self, agent: AgentId) -> PathBuf {
        let id = agent.0;
        self.agent_dir(agent)
            .join(format!("{id}_avatar_object.json"))
    }

    /// The directory containing in-world objects
    /// On disk: `~/.local/share/benthic/Objects/<sculpt_id>`
    pub fn object_dir(&self, sculpt: ObjectId) -> PathBuf {
        self.objects_root().join(sculpt.0.to_string())
    }

    /// Ensure the object directory exists using the provided Object ID
    /// On disk: `~/.local/share/benthic/Objects/<sculpt_id>`
    pub fn ensure_object_dir(&self, sculpt: ObjectId) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.object_dir(sculpt);
        ensure_dir(&dir)?;
        Ok(dir)
    }

    /// The JSON of the object
    /// On disk: `~/.local/share/benthic/Objects/<sculpt_id>/<sculpt_id>.json`
    pub fn object_json(&self, sculpt: ObjectId) -> PathBuf {
        let id = sculpt.0;
        self.object_dir(sculpt).join(format!("{id}.json"))
    }

    /// The generated gltf of the object
    /// On disk: `~/.local/share/benthic/Objects/<sculpt_id>/<sculpt_id>_high.gltf`
    pub fn object_high_gltf(&self, sculpt: ObjectId) -> PathBuf {
        let id = sculpt.0;
        self.object_dir(sculpt).join(format!("{id}_high.gltf"))
    }

    /// The raw downloaded mesh data of the object
    /// On disk: `~/.local/share/benthic/Objects/<sculpt_id>/<sculpt_id>.mesh`
    pub fn object_mesh_file(&self, sculpt: ObjectId) -> PathBuf {
        let id = sculpt.0;
        self.object_dir(sculpt).join(format!("{id}.mesh"))
    }

    /// The raw mesh manifest (first 4 KiB of the mesh)
    /// On disk: `~/.local/share/benthic/Objects/<sculpt_id>/<sculpt_id>_manifest.mesh`
    pub fn object_manifest_file(&self, sculpt: ObjectId) -> PathBuf {
        let id = sculpt.0;
        self.object_dir(sculpt).join(format!("{id}_manifest.mesh"))
    }

    /// The raw mesh skin data
    /// On disk: `~/.local/share/benthic/Objects/<sculpt_id>/<sculpt_id>_skin.mesh`
    pub fn object_skin_file(&self, sculpt: ObjectId) -> PathBuf {
        let id = sculpt.0;
        self.object_dir(sculpt).join(format!("{id}_skin.mesh"))
    }

    /// The raw LOD data for a given tier
    /// On disk: `~/.local/share/benthic/Objects/<sculpt_id>/<sculpt_id>_<tier>.mesh`
    pub fn object_lod_file(&self, sculpt: ObjectId, tier: LodTier) -> PathBuf {
        let id = sculpt.0;
        let tier_key = match tier {
            LodTier::Lowest => "lowest",
            LodTier::Low => "low",
            LodTier::Medium => "medium",
            LodTier::High => "high",
        };
        self.object_dir(sculpt)
            .join(format!("{id}_{tier_key}.mesh"))
    }
    /// The generated gltf for a specific LOD tier
    /// On disk: `~/.local/share/benthic/Objects/<sculpt_id>/<sculpt_id>_<tier>.gltf`
    pub fn object_lod_gltf(&self, sculpt: ObjectId, tier: LodTier) -> PathBuf {
        let id = sculpt.0;
        let tier_key = match tier {
            LodTier::Lowest => "lowest",
            LodTier::Low => "low",
            LodTier::Medium => "medium",
            LodTier::High => "high",
        };
        self.object_dir(sculpt)
            .join(format!("{id}_{tier_key}.gltf"))
    }

    pub fn object_lod_json(&self, sculpt: ObjectId, tier: LodTier) -> PathBuf {
        let id = sculpt.0;
        let tier_key = match tier {
            LodTier::Lowest => "lowest",
            LodTier::Low => "low",
            LodTier::Medium => "medium",
            LodTier::High => "high",
        };
        self.object_dir(sculpt)
            .join(format!("{id}_{tier_key}.json"))
    }

    pub fn ensure_sculpt_textures_dir(&self) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.sculpt_textures_root();
        ensure_dir(&dir)?;
        Ok(dir)
    }

    pub fn sculpt_texture_file(&self, texture_id: Uuid) -> PathBuf {
        self.sculpt_textures_root()
            .join(format!("{texture_id}.png"))
    }

    /// Ensure the texture directory exists
    /// On disk: `~/.local/share/benthic/Textures`
    pub fn ensure_textures_dir(&self) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.textures_root();
        ensure_dir(&dir)?;
        Ok(dir)
    }

    pub fn ensure_texture_dir(&self, texture_id: Uuid) -> std::io::Result<()> {
        std::fs::create_dir_all(self.texture_dir(texture_id))
    }

    pub fn texture_dir(&self, texture_id: Uuid) -> PathBuf {
        self.textures_root().join(texture_id.to_string())
    }

    pub fn png_texture_file(&self, texture_id: Uuid, level: u8) -> PathBuf {
        self.texture_dir(texture_id).join(format!("{level}.png"))
    }

    pub fn ktx2_texture_file(&self, texture_id: Uuid, level: u8) -> PathBuf {
        self.texture_dir(texture_id).join(format!("{level}.ktx2"))
    }

    pub fn texture_cache_file(&self, texture_id: Uuid, level: u8) -> PathBuf {
        self.texture_dir(texture_id)
            .join(format!("{level}.ktxcache"))
    }

    /// The location of the texture on disk, using the provided texture ID
    /// On disk: `~/.local/share/benthic/Textures/<texture_id>.png`
    pub fn texture_file(&self, texture_id: Uuid) -> PathBuf {
        self.textures_root().join(format!("{texture_id}.png"))
    }

    /// Ensure the materials directory exists
    /// On disk: `~/.local/share/benthic/Materials`
    pub fn ensure_materials_dir(&self) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.materials_root();
        ensure_dir(&dir)?;
        Ok(dir)
    }

    /// The location of the material on disk, using the provided material ID
    /// On disk: `~/.local/share/benthic/Materials/<material_id>.json`
    pub fn material_file(&self, material_id: Uuid) -> PathBuf {
        self.materials_root().join(format!("{material_id}.json"))
    }

    /// The location of the filtered animations dir on disk
    /// On disk: `~/.local/share/benthic/Animations/filtered_animations`
    pub fn filtered_animations_dir(&self) -> PathBuf {
        self.animations_root().join("filtered_animations")
    }

    /// Ensure the top-level filtered animations dir exists
    /// On disk: `~/.local/share/benthic/Animations/filtered_animations`
    pub fn ensure_filtered_animations_dir(&self) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.filtered_animations_dir();
        ensure_dir(&dir)?;
        Ok(dir)
    }

    /// The directory containing filtered animations, stripped down to animate specific skeletons
    /// On disk: `~/.local/share/benthic/Animations/filtered_animations/<animation_id>`
    pub fn filtered_animation_dir(&self, animation_id: Uuid) -> PathBuf {
        self.filtered_animations_dir()
            .join(animation_id.to_string())
    }

    /// Ensure a specific animation's filtered animation dir exists
    /// On disk: `~/.local/share/benthic/Animations/filtered_animations/<animation_id>`
    pub fn ensure_filtered_animation_dir(
        &self,
        animation_id: Uuid,
    ) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.filtered_animation_dir(animation_id);
        ensure_dir(&dir)?;
        Ok(dir)
    }

    /// Per-agent animation directory: Avatars/<agent_id>/animations/
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>/animations`
    pub fn agent_animation_dir(&self, agent: AgentId) -> PathBuf {
        self.agent_dir(agent).join("animations")
    }

    /// Ensure the per-agent animation directory exists, using the provided AgentID
    /// On disk: `~/.local/share/benthic/Avatars/<agent_id>/animations`
    pub fn ensure_agent_animation_dir(
        &self,
        agent: AgentId,
    ) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.agent_animation_dir(agent);
        ensure_dir(&dir)?;
        Ok(dir)
    }

    /// Per-prim cache dir, keyed by a 64-bit hash: Objects/prim_<hash>/
    /// On disk: `~/.local/share/benthic/Objects/prim_<hash>`
    pub fn prim_dir(&self, cache_key: u64) -> PathBuf {
        self.objects_root().join(format!("prim_{cache_key:016x}"))
    }

    /// Ensure the prim dir exists, using the provided cache key
    /// On disk: `~/.local/share/benthic/Objects/prim_<hash>`
    pub fn ensure_prim_dir(&self, cache_key: u64) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.prim_dir(cache_key);
        ensure_dir(&dir)?;
        Ok(dir)
    }

    /// The path to the generated JSON of the prim, using the provided cache key
    /// On disk: `~/.local/share/benthic/Objects/prim_<hash>/<cache_key>.json`
    pub fn prim_json(&self, cache_key: u64) -> PathBuf {
        self.prim_dir(cache_key).join(format!("{cache_key}.json"))
    }

    /// The path to the generated GLTF of the prim, using the provided cache key
    /// On disk: `~/.local/share/benthic/Objects/prim_<hash>/<cache_key>.gltf`
    pub fn prim_gltf(&self, cache_key: u64) -> PathBuf {
        self.prim_dir(cache_key).join(format!("{cache_key}.gltf"))
    }

    /// The path on disk to the empty object. This is used in lieu of rendering a real object in
    /// cases where objects fail to download or build. This ensures parenting doesn't break for
    /// child objects.
    /// On disk: `~/.local/share/benthic/Objects/empty`
    pub fn empty_object_dir(&self) -> PathBuf {
        self.objects_root().join("empty")
    }
    /// Ensure the empty object dir exists
    /// On disk: `~/.local/share/benthic/Objects/empty`
    pub fn ensure_empty_object_dir(&self) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.empty_object_dir();
        ensure_dir(&dir)?;
        Ok(dir)
    }
    /// The path on disk to the object update, using the provided object ID
    /// On disk: `~/.local/share/benthic/ObjectUpdates/<object_id>_ObjectUpdate.json`
    pub fn object_update_json(&self, object: ObjectId) -> PathBuf {
        let id = object.0;
        self.object_updates_root()
            .join(format!("{id}_ObjectUpdate.json"))
    }

    /// Ensure the object updates directory exists
    /// On disk: `~/.local/share/benthic/ObjectUpdates`
    pub fn ensure_object_updates_dir(&self) -> Result<PathBuf, ProtocolSessionError> {
        let dir = self.object_updates_root();
        ensure_dir(&dir)?;
        Ok(dir)
    }

    /// The path on disk to the inventory database
    /// On disk: `~/.local/share/benthic/inventory.db`
    pub fn inventory_db(&self) -> PathBuf {
        self.root.join("inventory.db")
    }

    /// The path on disk to the login conf, which stores login credentials between sessions
    /// On disk: `~/.local/share/benthic/login_conf.json`
    pub fn login_conf_json(&self) -> PathBuf {
        self.root.join("login_conf.json")
    }

    /// Ensure the layout of the default folders is established
    pub fn ensure_layout(&self) -> Result<(), ProtocolSessionError> {
        for dir in [
            self.agents_root(),
            self.objects_root(),
            self.object_updates_root(),
            self.textures_root(),
            self.sculpt_textures_root(),
            self.materials_root(),
            self.animations_root(),
            self.land_root(),
            self.filtered_animations_dir(),
        ] {
            ensure_dir(&dir)?;
        }
        Ok(())
    }
}

fn ensure_dir(dir: &Path) -> Result<(), ProtocolSessionError> {
    std::fs::create_dir_all(dir).map_err(|e| ProtocolSessionError::DirCreation {
        dir: dir.to_path_buf(),
        error: e,
    })
}

/// Initialize the viewer's cache in the share dir on disk.
pub fn initialize_share_dir() -> Result<BenthicDirs, ProtocolSessionError> {
    let data_dir = dirs::data_dir().ok_or(ProtocolSessionError::NotFound {})?;
    let share_dir = data_dir.join("benthic");
    ensure_dir(&share_dir)?;
    Ok(BenthicDirs::new(share_dir))
}

/// Where a JSON blob belongs.
pub enum CacheDir {
    /// Per-agent object: Agents/<agent_id>/<object_id>.json
    AgentObject {
        /// The ID of the agent the object belongs to
        agent: AgentId,
        /// The object ID of the object being cached
        object: ObjectId,
    },
    /// Per-object (non-agent): Objects/<sculpt_id>/<filename>.json
    Object(ObjectId),
    /// Land: land/<filename>.json
    Land,
}

/// Serialize a Rust object and write its JSON to the correct directory.
///
/// `filename` is the stem, `.json` is appended. For `CacheDir::AgentObject`
/// the filename is forced to the object id so the layout invariant
/// `agents/<agent_id>/<object_id>.json` holds.
pub fn write_json<T: Serialize>(
    dirs: &BenthicDirs,
    data: &T,
    filename: &str,
    cache_dir: CacheDir,
) -> Result<PathBuf, ProtocolSessionError> {
    let path = match cache_dir {
        CacheDir::AgentObject { agent, object } => {
            // Ignore `filename` here: the invariant is the object id.
            dirs.ensure_agent_dir(agent)?;
            dirs.agent_object_json(agent, object)
        }
        CacheDir::Object(sculpt) => {
            let dir = dirs.ensure_object_dir(sculpt)?;
            dir.join(format!("{filename}.json"))
        }
        CacheDir::Land => {
            let dir = dirs.land_root();
            ensure_dir(&dir)?;
            dir.join(format!("{filename}.json"))
        }
    };

    let json =
        serde_json::to_vec(data).map_err(|error| ProtocolSessionError::JsonWriteError { error })?;

    // Atomic-ish write: temp then rename, so a crash doesn't leave a
    // half-written file that a loader later picks up.
    let tmp = path.with_extension("json.tmp");
    File::create(&tmp)?.write_all(&json)?;
    std::fs::rename(&tmp, &path)?;

    Ok(path)
}
