use crate::actors::OptimizationActor;
use crate::actors::SessionActor;
use actix::Addr;
use actix::AsyncContext;
use actix::Handler;
use actix::Message;
use actix::ResponseFuture;
use benthic_protocol::session::rate_limiter::RateLimiter;
use benthic_protocol::session::storage::BenthicDirs;
use benthic_protocol::session::storage::ObjectId;
use benthic_protocol::session::types::AssetKey;
use benthic_protocol::session::types::DownloadState;
use futures::future::join_all;
use glam::Vec3;
use ktx::encode_params::KTX_BASIS_PARAMS_SIZE;
use ktx::encode_params::KTX_PACK_UASTC_LEVEL_DEFAULT;
use ktx::encode_params::{BasisParams, KTX_BASIS_CODEC_UASTC_LDR_4X4};
use ktx::{Texture2, TextureCreateInfo, TextureCreateStorage};
use log::{debug, error};
use metaverse_messages::http::capabilities::Capability;
use metaverse_messages::udp::object::util::PBRMaterial;
use metaverse_objects::download_asset::DecodedDiscardLevel;
use metaverse_objects::download_asset::download_material;
use metaverse_objects::download_asset::download_mesh_lod;
use metaverse_objects::download_asset::download_mesh_manifest;
use metaverse_objects::download_asset::download_mesh_skin;
use metaverse_objects::download_asset::download_sculpt_texture;
use metaverse_objects::errors::DownloadError;
use metaverse_store::errors::InventoryError;
use postcard::from_bytes;
use postcard::to_allocvec;
use priority_queue::PriorityQueue;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrd};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Notify, watch};
use uuid::Uuid;

#[derive(Debug, Clone, Eq)]
pub struct PriorityEntry {
    pub lod_weight: u32,
    pub distance: u32,
    pub age: u32,
    pub seq: u64,
}
impl PriorityEntry {
    pub fn new(key: &AssetKey, distance_m: Option<f32>, dependency_boost: u32, seq: u64) -> Self {
        Self {
            lod_weight: key.weight().saturating_add(dependency_boost),
            distance: match distance_m {
                Some(d) => (d.max(0.0) / 10.0) as u32,
                None => u32::MAX,
            },
            age: 0,
            seq,
        }
    }
}
impl PartialEq for PriorityEntry {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Ord for PriorityEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        let score = |e: &PriorityEntry| -> i64 {
            let prox = e.distance.min(1000) as i64;
            (e.lod_weight as i64) - prox
        };
        score(self)
            .cmp(&score(other))
            .then_with(|| self.age.cmp(&other.age))
            .then_with(|| other.seq.cmp(&self.seq))
    }
}
impl PartialOrd for PriorityEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Default)]
pub struct PriorityHint {
    pub object_position: Option<Vec3>,
    pub dependency_boost: u32,
}

#[derive(Debug, Clone)]
pub struct QueueItem {
    pub entry: PriorityEntry,
    pub asset_path: PathBuf,
    pub hint: PriorityHint,
    pub retry_count: u32,
    pub enqueued_at: Instant,
}
impl PartialEq for QueueItem {
    fn eq(&self, other: &Self) -> bool {
        self.entry == other.entry
    }
}
impl Eq for QueueItem {}
impl PartialOrd for QueueItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for QueueItem {
    fn cmp(&self, other: &Self) -> Ordering {
        self.entry.cmp(&other.entry)
    }
}

pub struct AssetQueue {
    heap: Mutex<PriorityQueue<AssetKey, QueueItem>>,
    inflight: Mutex<HashMap<AssetKey, watch::Sender<DownloadState>>>,
    /// Keys for which the texture/material fan-out has already been dispatched.
    /// Prevents re-fanning-out discard levels or materials on retry.
    fanned_out: Mutex<HashSet<AssetKey>>,
    wake: Notify,
    max_concurrent: usize,
    next_seq: AtomicU64,
}

impl AssetQueue {
    pub fn new(max_concurrent: usize) -> Arc<Self> {
        Arc::new(Self {
            heap: Mutex::new(PriorityQueue::new()),
            inflight: Mutex::new(HashMap::new()),
            fanned_out: Mutex::new(HashSet::new()),
            wake: Notify::new(),
            max_concurrent,
            next_seq: AtomicU64::new(0),
        })
    }

    pub fn next_seq(&self) -> u64 {
        self.next_seq.fetch_add(1, AtomicOrd::Relaxed)
    }

    pub async fn enqueue(
        &self,
        key: AssetKey,
        entry: PriorityEntry,
        asset_path: PathBuf,
        hint: PriorityHint,
    ) -> watch::Receiver<DownloadState> {
        // Fast path: already inflight.
        if let Some(tx) = self.inflight.lock().await.get(&key) {
            return tx.subscribe();
        }

        let (tx, rx) = watch::channel(DownloadState::Downloading);
        {
            let mut inflight = self.inflight.lock().await;
            if let Some(existing) = inflight.get(&key) {
                return existing.subscribe();
            }
            inflight.insert(key.clone(), tx);
        }

        {
            let mut heap = self.heap.lock().await;

            let old = heap.push(
                key.clone(),
                QueueItem {
                    entry: entry.clone(),
                    asset_path,
                    hint,
                    retry_count: 0,
                    enqueued_at: Instant::now(),
                },
            );
            if let Some(old) = old {
                // There was a stale heap entry with no inflight tx. Replace it
                // with the fresh item (push already did that) and keep the newer
                // priority. Do NOT drop the inflight tx we just inserted.
                debug_assert!(false, "heap already contained {key:?} with no inflight tx");
                if old.entry > entry {
                    // Preserve the higher-priority entry that was already queued.
                    heap.change_priority(&key, old);
                }
            }
        }

        self.wake.notify_one();
        rx
    }

    pub async fn bump(&self, key: &AssetKey, new_entry: PriorityEntry) {
        let mut heap = self.heap.lock().await;
        if let Some((_, item)) = heap.get(key) {
            if new_entry > item.entry {
                let hint = item.hint.clone();
                let retry_count = item.retry_count;
                let enqueued_at = item.enqueued_at;
                let asset_path = item.asset_path.clone();
                heap.change_priority(
                    key,
                    QueueItem {
                        entry: new_entry,
                        asset_path,
                        hint,
                        retry_count,
                        enqueued_at,
                    },
                );
                drop(heap);
                self.wake.notify_one();
            }
        }
    }

    pub async fn pop(&self) -> (AssetKey, QueueItem) {
        loop {
            // Register interest BEFORE checking the heap so a notify_one() that
            // fires between the check and the await is not lost.
            let notified = self.wake.notified();
            tokio::pin!(notified);

            if let Some(pair) = self.heap.lock().await.pop() {
                return pair;
            }

            notified.await;
        }
    }

    pub async fn tick_age(&self) {
        let mut heap = self.heap.lock().await;
        let keys: Vec<AssetKey> = heap.iter().map(|(k, _)| k.clone()).collect();
        for key in keys {
            let Some((_, item)) = heap.get(&key) else {
                continue;
            };
            let waited = item.enqueued_at.elapsed().as_secs();
            let new_age = (waited / 2).min(30) as u32;
            if new_age != item.entry.age {
                let mut entry = item.entry.clone();
                entry.age = new_age;
                let hint = item.hint.clone();
                let retry_count = item.retry_count;
                let enqueued_at = item.enqueued_at;
                let asset_path = item.asset_path.clone();
                heap.change_priority(
                    &key,
                    QueueItem {
                        entry,
                        asset_path,
                        hint,
                        retry_count,
                        enqueued_at,
                    },
                );
            }
        }
    }

    pub async fn complete(&self, key: &AssetKey, path: PathBuf) {
        self.heap.lock().await.remove(key);
        self.fanned_out.lock().await.remove(key);
        let tx = self.inflight.lock().await.remove(key);
        if let Some(tx) = tx {
            let _ = tx.send(DownloadState::Complete(path));
        }
    }

    pub async fn fail(&self, key: &AssetKey, err: String) {
        self.heap.lock().await.remove(key);
        self.fanned_out.lock().await.remove(key);
        let tx = self.inflight.lock().await.remove(key);
        if let Some(tx) = tx {
            let _ = tx.send(DownloadState::Failed(err));
        }
    }

    /// Requeue an item. The key stays in `inflight` so existing watchers keep
    /// waiting and `enqueue` dedups against it.
    pub async fn requeue(&self, key: AssetKey, item: QueueItem, backoff: Duration) {
        tokio::time::sleep(backoff).await;
        self.heap.lock().await.push(key, item);
        self.wake.notify_one();
    }

    /// Returns true the first time a key is marked as fanned out.
    pub async fn mark_fanned_out(&self, key: &AssetKey) -> bool {
        self.fanned_out.lock().await.insert(key.clone())
    }

    pub async fn run_scheduler(self: Arc<Self>, addr: actix::Addr<SessionActor>) {
        let sem = Arc::new(tokio::sync::Semaphore::new(self.max_concurrent));
        loop {
            let permit = Arc::clone(&sem)
                .acquire_owned()
                .await
                .expect("scheduler semaphore closed");
            let (key, item) = self.pop().await;
            let q = Arc::clone(&self);
            let addr = addr.clone();
            tokio::spawn(async move {
                let _permit = permit;
                run_download(q, addr, key, item).await;
            });
        }
    }
}

pub fn resolve_asset_path(dirs: &BenthicDirs, key: &AssetKey) -> Result<PathBuf, InventoryError> {
    match key {
        AssetKey::MeshManifest(id) => {
            let oid = ObjectId(*id);
            dirs.ensure_object_dir(oid)?;
            Ok(dirs.object_manifest_file(oid))
        }

        AssetKey::MeshSkin(id, _) => {
            let oid = ObjectId(*id);
            dirs.ensure_object_dir(oid)?;
            Ok(dirs.object_skin_file(oid))
        }

        AssetKey::MeshLod(id, tier, _) => {
            let oid = ObjectId(*id);
            dirs.ensure_object_dir(oid)?;
            Ok(dirs.object_lod_file(oid, *tier))
        }

        AssetKey::Texture(id) => {
            dirs.ensure_texture_dir(*id)?;
            Ok(dirs.png_texture_file(*id, 0))
        }

        AssetKey::SculptTexture(id) => {
            dirs.ensure_sculpt_textures_dir()?;
            Ok(dirs.sculpt_texture_file(*id))
        }

        AssetKey::TextureDiscardLevel(id, level, _) => {
            dirs.ensure_texture_dir(*id)?;
            Ok(dirs.png_texture_file(*id, *level))
        }

        AssetKey::Material(id) => {
            dirs.ensure_materials_dir()?;
            Ok(dirs.material_file(*id))
        }
    }
}

const MAX_RETRIES: u32 = 5;

pub struct DownloadDeps {
    pub http_client: reqwest::Client,
    pub rate_limiter: Arc<RateLimiter>,
    pub endpoint: String,
    pub optimization_actor: Option<Addr<OptimizationActor>>,
    pub session_actor: Addr<SessionActor>,
    pub parent_hint: PriorityHint,
}

async fn run_download(
    queue: Arc<AssetQueue>,
    addr: actix::Addr<SessionActor>,
    key: AssetKey,
    item: QueueItem,
) {
    debug!("run_download start: {key:?} retry={} ", item.retry_count);

    let Some(mut deps) = addr.send(GetDownloadDeps).await.ok().flatten() else {
        // No capability URL / actor unavailable. Count this as a retry so we
        // don't spin forever when the session has no ViewerAsset capability.
        let mut retry_item = item;
        retry_item.retry_count += 1;
        if retry_item.retry_count > MAX_RETRIES {
            error!("{key:?} failed: download deps unavailable after {MAX_RETRIES} retries");
            queue
                .fail(
                    &key,
                    "no download deps (capability/actor unavailable)".into(),
                )
                .await;
            addr.do_send(RegisterPermanentFailure(key));
            return;
        }
        queue.requeue(key, retry_item, Duration::from_secs(1)).await;
        return;
    };
    deps.parent_hint = item.hint.clone();

    enum Outcome {
        Ok(PathBuf),
        Retryable { network_overloaded: bool },
        Fatal(String),
    }

    let outcome = match perform_download(&queue, &key, &item.asset_path, &deps).await {
        Ok(path) => Outcome::Ok(path),
        Err(DownloadError::Retryable {
            network_overloaded, ..
        }) => Outcome::Retryable { network_overloaded },
        Err(e) => Outcome::Fatal(e.to_string()),
    };

    match outcome {
        Outcome::Ok(path) => {
            queue.complete(&key, path).await;
        }
        Outcome::Retryable { network_overloaded } => {
            let mut retry_item = item;
            retry_item.retry_count += 1;
            if retry_item.retry_count > MAX_RETRIES {
                queue.fail(&key, "max retries exceeded".into()).await;
                addr.do_send(RegisterPermanentFailure(key));
                return;
            }
            retry_item.entry.lod_weight = retry_item.entry.lod_weight.saturating_sub(100);
            let backoff = if network_overloaded {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(1)
            };
            debug!(
                "requeue: {key:?} retry={} backoff={backoff:?}",
                retry_item.retry_count
            );
            queue.requeue(key, retry_item, backoff).await;
        }
        Outcome::Fatal(msg) => {
            error!("{} download failed permanently: {msg}", key);
            addr.do_send(RegisterPermanentFailure(key.clone()));
            queue.fail(&key, msg).await;
        }
    }
}

async fn perform_download(
    queue: &Arc<AssetQueue>,
    key: &AssetKey,
    asset_path: &PathBuf,
    deps: &DownloadDeps,
) -> Result<PathBuf, DownloadError> {
    match key {
        AssetKey::MeshManifest(id) => {
            download_mesh_manifest(
                *id,
                &deps.endpoint,
                asset_path,
                deps.http_client.clone(),
                deps.rate_limiter.clone(),
            )
            .await?;
        }
        AssetKey::MeshLod(id, tier, span) => {
            download_mesh_lod(
                *id,
                *tier,
                *span,
                &deps.endpoint,
                asset_path,
                deps.http_client.clone(),
                deps.rate_limiter.clone(),
            )
            .await?;
        }
        AssetKey::MeshSkin(id, span) => {
            download_mesh_skin(
                *id,
                *span,
                &deps.endpoint,
                asset_path,
                deps.http_client.clone(),
                deps.rate_limiter.clone(),
            )
            .await?;
        }
        AssetKey::SculptTexture(id) => {
            download_sculpt_texture(
                *id,
                &deps.endpoint,
                asset_path,
                deps.http_client.clone(),
                deps.rate_limiter.clone(),
            )
            .await?;
        }
        AssetKey::TextureDiscardLevel(id, level, total_levels) => {
            let optimizer = deps
                .optimization_actor
                .as_ref()
                .ok_or(DownloadError::OptimizerUnavailable {})?;

            let decoded = metaverse_objects::download_asset::download_texture_discard_level(
                *id,
                *level,
                *total_levels,
                None,
                &deps.endpoint,
                deps.http_client.clone(),
                deps.rate_limiter.clone(),
            )
            .await?;

            optimizer.do_send(CompressTexture {
                texture_id: *id,
                out_path: asset_path.clone(),
                decoded,
            });
        }
        AssetKey::Texture(id) => {
            let optimizer = deps
                .optimization_actor
                .as_ref()
                .ok_or(DownloadError::OptimizerUnavailable {})?;

            let (header, level0) = metaverse_objects::download_asset::download_texture_base(
                *id,
                &deps.endpoint,
                deps.http_client.clone(),
                deps.rate_limiter.clone(),
            )
            .await?;

            optimizer
                .send(CompressTexture {
                    texture_id: *id,
                    out_path: asset_path.clone(),
                    decoded: level0,
                })
                .await
                .map_err(|e| DownloadError::OptimizerChannelError {
                    error: e.to_string(),
                })?
                .map_err(|e| DownloadError::OptimizerFailed { error: e })?;

            // Only fan out discard levels once per texture, even if the base
            // texture download is retried.
            if queue.mark_fanned_out(key).await {
                let total_levels = header.total_levels;
                let texture_id = *id;
                let object_position = deps.parent_hint.object_position;
                let addr = deps.session_actor.clone();

                tokio::spawn(async move {
                    for level in 1..=total_levels {
                        let hint = PriorityHint {
                            object_position,
                            dependency_boost: if level == 1 { 10 } else { 0 },
                        };
                        addr.do_send(GetAsset {
                            key: AssetKey::TextureDiscardLevel(texture_id, level, total_levels),
                            hint,
                        });
                    }
                });
            }
        }
        AssetKey::Material(id) => {
            download_material(
                *id,
                &deps.endpoint,
                asset_path,
                deps.http_client.clone(),
                deps.rate_limiter.clone(),
            )
            .await?;

            let bytes = tokio::fs::read(asset_path)
                .await
                .map_err(|e| DownloadError::FileSystemError { error: e.into() })?;
            let material_data = serde_llsd_benthic::auto_from_bytes(&bytes)?;
            let material = PBRMaterial::from_llsd(material_data)?;

            let texture_ids: HashSet<Uuid> = material
                .image_uris()
                .filter_map(|uri| Uuid::parse_str(uri).ok())
                .collect();

            // Only fan out texture downloads once per material.
            if queue.mark_fanned_out(key).await {
                let addr = deps.session_actor.clone();
                let parent_hint = deps.parent_hint.clone();
                for texture_id in texture_ids {
                    addr.do_send(GetAsset {
                        key: AssetKey::Texture(texture_id),
                        hint: parent_hint.clone(),
                    });
                }
            }
        }
    }
    Ok(asset_path.clone())
}

#[derive(Message)]
#[rtype(result = "Result<AssetRequest, String>")]
pub struct GetAsset {
    pub key: AssetKey,
    pub hint: PriorityHint,
}

impl Handler<GetAsset> for SessionActor {
    type Result = ResponseFuture<Result<AssetRequest, String>>;

    fn handle(&mut self, msg: GetAsset, _ctx: &mut Self::Context) -> Self::Result {
        if self.permanent_failures.contains(&msg.key) {
            return Box::pin(async { Err("Asset is in permanent failures list".to_string()) });
        }

        let queue = Arc::clone(&self.asset_queue);
        let dirs = self.session_context.dirs.clone();

        let agent_position = self.session.as_ref().and_then(|s| {
            self.session_context
                .agent_id
                .get()
                .and_then(|id| s.avatars.get(&id))
                .map(|av| av.position)
        });

        Box::pin(async move {
            let asset_path = resolve_asset_path(&dirs, &msg.key).map_err(|e| e.to_string())?;

            if tokio::fs::try_exists(&asset_path)
                .await
                .map_err(|e| DownloadError::FileSystemError { error: e.into() }.to_string())?
            {
                return Ok(AssetRequest::Ready(asset_path));
            }

            let distance_m = match (msg.hint.object_position, agent_position) {
                (Some(obj), Some(agent)) => {
                    let dx = obj[0] - agent[0];
                    let dy = obj[1] - agent[1];
                    let dz = obj[2] - agent[2];
                    Some((dx * dx + dy * dy + dz * dz).sqrt())
                }
                _ => None,
            };

            let entry = PriorityEntry::new(
                &msg.key,
                distance_m,
                msg.hint.dependency_boost,
                queue.next_seq(),
            );
            let rx = queue.enqueue(msg.key, entry, asset_path, msg.hint).await;
            Ok(AssetRequest::Pending(rx))
        })
    }
}

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone)]
pub struct TextureCache {
    pub texture_id: Uuid,
    pub vk_format: u32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub levels: Vec<CachedLevel>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct CachedLevel {
    pub level: u8,
    pub width: u32,
    pub height: u32,
    /// UASTC-compressed payload for this level (without KTX2 container).
    pub compressed: Vec<u8>,
}

#[derive(Message)]
#[rtype(result = "Result<(), String>")]
pub struct CompressTexture {
    pub texture_id: Uuid,
    pub out_path: PathBuf,
    pub decoded: DecodedDiscardLevel,
}

impl Handler<CompressTexture> for OptimizationActor {
    type Result = ResponseFuture<Result<(), String>>;

    fn handle(&mut self, msg: CompressTexture, _ctx: &mut Self::Context) -> Self::Result {
        let dirs = self.session_context.dirs.clone();

        Box::pin(async move {
            let texture_id = msg.texture_id;
            let level = msg.decoded.level;

            // Generate the PNG independently of KTX2 processing.
            write_png_level(
                &dirs,
                texture_id,
                level,
                msg.decoded.width,
                msg.decoded.height,
                &msg.decoded.pixels,
            )
            .await?;

            // Generate/update the KTX2 independently.
            build_ktx2_level(&dirs, texture_id, &msg.decoded).await?;

            Ok(())
        })
    }
}

async fn write_png_level(
    dirs: &BenthicDirs,
    texture_id: Uuid,
    level: u8,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Result<(), String> {
    let mut png_bytes = Vec::new();

    {
        let mut encoder = png::Encoder::new(&mut png_bytes, width, height);

        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);

        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("PNG header failed: {e}"))?;

        writer
            .write_image_data(pixels)
            .map_err(|e| format!("PNG encoding failed: {e}"))?;
    }

    let png_path = dirs.png_texture_file(texture_id, level);

    tokio::fs::write(&png_path, png_bytes)
        .await
        .map_err(|e| format!("write PNG failed: {e}"))?;

    log::info!("Wrote RGBA PNG texture {texture_id} level {level}: {width}x{height}");

    Ok(())
}

async fn build_ktx2_level(
    dirs: &BenthicDirs,
    texture_id: Uuid,
    decoded: &DecodedDiscardLevel,
) -> Result<(), String> {
    let level = decoded.level;
    let cache_path = dirs.texture_cache_file(texture_id, level);

    if tokio::fs::try_exists(&cache_path).await.unwrap_or(false) {
        return Ok(());
    }

    let expected_rgba_size = (decoded.width as usize)
        .checked_mul(decoded.height as usize)
        .and_then(|size| size.checked_mul(4))
        .ok_or("RGBA image size overflow")?;

    if decoded.pixels.len() != expected_rgba_size {
        return Err(format!(
            "Invalid decoded image: {}x{} requires {} RGBA bytes, got {}",
            decoded.width,
            decoded.height,
            expected_rgba_size,
            decoded.pixels.len(),
        ));
    }

    let create_info = TextureCreateInfo {
        vk_format: ktx::VkFormat::R8G8B8A8_SRGB,
        base_width: decoded.width,
        base_height: decoded.height,
        base_depth: 1,
        num_dimensions: 2,
        num_levels: 1,
        num_layers: 1,
        num_faces: 1,
        is_array: false,
        generate_mipmaps: false,
        ..Default::default()
    };

    let mut texture = Texture2::create(&create_info, TextureCreateStorage::AllocStorage)
        .map_err(|e| format!("ktx create failed: {e:?}"))?;

    texture
        .set_image_from_memory(0, 0, 0, &decoded.pixels)
        .map_err(|e| format!("set image failed: {e:?}"))?;

    let params = BasisParams {
        struct_size: KTX_BASIS_PARAMS_SIZE,
        codec: KTX_BASIS_CODEC_UASTC_LDR_4X4,
        thread_count: 1,
        input_swizzle: *b"rgba",
        uastc_flags: KTX_PACK_UASTC_LEVEL_DEFAULT,
        ..Default::default()
    };

    texture
        .compress_basis_ex(&params)
        .map_err(|e| format!("basis encode failed: {e:?}"))?;

    let ktx_bytes = texture
        .write_to_memory()
        .map_err(|e| format!("write_to_memory failed: {e:?}"))?;

    let entry = texture
        .level_index()
        .first()
        .ok_or_else(|| "No KTX2 level index".to_string())?;

    let start = entry.byte_offset as usize;
    let end = start
        .checked_add(entry.byte_length as usize)
        .ok_or("KTX2 level data range overflow")?;

    let compressed = ktx_bytes
        .get(start..end)
        .ok_or("Invalid KTX2 level data range")?
        .to_vec();

    let new_level = CachedLevel {
        level,
        width: decoded.width,
        height: decoded.height,
        compressed,
    };

    if level == 0 {
        let cache = TextureCache {
            texture_id,
            vk_format: u32::from(ktx::VkFormat::UNDEFINED),
            pixel_width: decoded.width,
            pixel_height: decoded.height,
            levels: vec![new_level],
        };

        let cache_bytes = to_allocvec(&cache).map_err(|e| format!("encode cache failed: {e}"))?;

        tokio::fs::write(&cache_path, cache_bytes)
            .await
            .map_err(|e| format!("write cache failed: {e}"))?;

        rebuild_ktx2_from_cache(&cache, &dirs.ktx2_texture_file(texture_id, 0))?;

        return Ok(());
    }

    let prev_path = dirs.texture_cache_file(texture_id, level - 1);

    let bytes = tokio::fs::read(&prev_path)
        .await
        .map_err(|e| format!("read previous cache failed: {e}"))?;

    let mut cache = from_bytes::<TextureCache>(&bytes)
        .map_err(|e| format!("decode previous cache failed: {e}"))?;

    cache.levels.retain(|l| l.level != level);
    cache.levels.push(new_level);
    cache.levels.sort_by_key(|l| std::cmp::Reverse(l.level));

    let cache_bytes = to_allocvec(&cache).map_err(|e| format!("encode cache failed: {e}"))?;

    tokio::fs::write(&cache_path, cache_bytes)
        .await
        .map_err(|e| format!("write cache failed: {e}"))?;

    rebuild_ktx2_from_cache(&cache, &dirs.ktx2_texture_file(texture_id, level))?;

    Ok(())
}

fn rebuild_ktx2_from_cache(cache: &TextureCache, out_path: &Path) -> Result<(), String> {
    let level_count = cache.levels.len() as u32;

    if level_count == 0 {
        return Err("empty cache".into());
    }

    const IDENTIFIER: [u8; 12] = [
        0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
    ];

    let header_end = 12 + 68;
    let level_index_end = header_end + level_count as usize * 24;

    let dfd = get_uastc_dfd(true);

    let dfd_offset = level_index_end as u32;
    let dfd_length = dfd.len() as u32;

    let data_start = align_up(level_index_end + dfd.len(), 8);

    let write_u32 = |buf: &mut [u8], off: usize, val: u32| {
        buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
    };

    let write_u64 = |buf: &mut [u8], off: usize, val: u64| {
        buf[off..off + 8].copy_from_slice(&val.to_le_bytes());
    };

    let mut level_offsets = Vec::with_capacity(cache.levels.len());
    let mut cursor = data_start;

    for lvl in &cache.levels {
        let blocks_x = (lvl.width as u64).div_ceil(4);
        let blocks_y = (lvl.height as u64).div_ceil(4);

        let expected_size = blocks_x
            .checked_mul(blocks_y)
            .and_then(|blocks| blocks.checked_mul(16))
            .ok_or("UASTC level size overflow")?;

        let actual_size = lvl.compressed.len() as u64;

        if actual_size != expected_size {
            return Err(format!(
                "UASTC level {} has invalid payload size: \
                 {}x{}, expected {} bytes, got {} bytes",
                lvl.level, lvl.width, lvl.height, expected_size, actual_size,
            ));
        }

        cursor = align_up(cursor, 8);
        level_offsets.push(cursor);

        cursor = cursor
            .checked_add(lvl.compressed.len())
            .ok_or("KTX2 file size overflow")?;
    }

    let mut out = vec![0u8; cursor];

    out[0..12].copy_from_slice(&IDENTIFIER);

    write_u32(&mut out, 12, cache.vk_format);
    write_u32(&mut out, 16, 1);
    write_u32(&mut out, 20, cache.pixel_width);
    write_u32(&mut out, 24, cache.pixel_height);
    write_u32(&mut out, 28, 0);
    write_u32(&mut out, 32, 0);
    write_u32(&mut out, 36, 1);
    write_u32(&mut out, 40, level_count);
    write_u32(&mut out, 44, 0);
    write_u32(&mut out, 48, dfd_offset);
    write_u32(&mut out, 52, dfd_length);
    write_u32(&mut out, 56, 0);
    write_u32(&mut out, 60, 0);
    write_u64(&mut out, 64, 0);
    write_u64(&mut out, 72, 0);

    for (i, lvl) in cache.levels.iter().enumerate() {
        let entry = header_end + i * 24;
        let actual_size = lvl.compressed.len() as u64;

        write_u64(&mut out, entry, level_offsets[i] as u64);
        write_u64(&mut out, entry + 8, actual_size);
        write_u64(&mut out, entry + 16, actual_size);
    }

    out[dfd_offset as usize..dfd_offset as usize + dfd.len()].copy_from_slice(&dfd);

    for (i, lvl) in cache.levels.iter().enumerate() {
        let offset = level_offsets[i];

        out[offset..offset + lvl.compressed.len()].copy_from_slice(&lvl.compressed);
    }

    std::fs::write(out_path, out).map_err(|e| format!("write KTX2 failed: {e}"))?;

    Ok(())
}

fn align_up(value: usize, alignment: usize) -> usize {
    (value + alignment - 1) & !(alignment - 1)
}

fn get_uastc_dfd(srgb: bool) -> Vec<u8> {
    let mut dfd = Vec::with_capacity(44);

    dfd.extend_from_slice(&44u32.to_le_bytes());
    dfd.extend_from_slice(&0u32.to_le_bytes());
    dfd.extend_from_slice(&2u16.to_le_bytes());
    dfd.extend_from_slice(&40u16.to_le_bytes());

    dfd.push(166);
    dfd.push(1);
    dfd.push(if srgb { 2 } else { 1 });
    dfd.push(1);

    dfd.extend_from_slice(&[3, 3, 0, 0]);
    dfd.extend_from_slice(&[16, 0, 0, 0, 0, 0, 0, 0]);

    dfd.extend_from_slice(&0u16.to_le_bytes());
    dfd.push(127);
    dfd.push(3);

    dfd.extend_from_slice(&[0, 0, 0, 0]);
    dfd.extend_from_slice(&0u32.to_le_bytes());
    dfd.extend_from_slice(&u32::MAX.to_le_bytes());

    dfd
}

#[derive(Message)]
#[rtype(result = "()")]
pub struct RegisterPermanentFailure(pub AssetKey);

impl Handler<RegisterPermanentFailure> for SessionActor {
    type Result = ();
    fn handle(&mut self, msg: RegisterPermanentFailure, _ctx: &mut Self::Context) -> Self::Result {
        self.permanent_failures.insert(msg.0);
    }
}

#[derive(Message)]
#[rtype(result = "Option<DownloadDeps>")]
pub struct GetDownloadDeps;

impl Handler<GetDownloadDeps> for SessionActor {
    type Result = Option<DownloadDeps>;
    fn handle(&mut self, _msg: GetDownloadDeps, ctx: &mut Self::Context) -> Self::Result {
        let endpoint = self
            .session
            .as_ref()
            .and_then(|s| s.capability_urls.get(&Capability::ViewerAsset).cloned())?;
        Some(DownloadDeps {
            http_client: self.http_client.clone(),
            rate_limiter: self.rate_limiter.clone(),
            endpoint,
            optimization_actor: self.optimization_actor.clone(),
            session_actor: ctx.address(),
            parent_hint: PriorityHint::default(),
        })
    }
}

pub enum AssetRequest {
    Ready(PathBuf),
    Pending(watch::Receiver<DownloadState>),
}

pub async fn resolve_asset(
    addr: actix::Addr<SessionActor>,
    key: AssetKey,
    hint: PriorityHint,
) -> Result<PathBuf, String> {
    let request = addr
        .send(GetAsset { key, hint })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;

    match request {
        AssetRequest::Ready(path) => Ok(path),
        AssetRequest::Pending(mut rx) => loop {
            match rx.borrow_and_update().clone() {
                DownloadState::Complete(path) => return Ok(path),
                DownloadState::Failed(error) => return Err(error),
                DownloadState::Downloading => {}
            }
            if rx.changed().await.is_err() {
                return Err("Asset download channel closed".into());
            }
        },
    }
}

pub async fn face_textures_or_fallback(
    addr: &actix::Addr<SessionActor>,
    textures: &Option<metaverse_messages::utils::texture_entry::TextureEntries>,
    hint: PriorityHint,
) -> HashMap<u32, PathBuf> {
    let Some(textures) = textures else {
        return HashMap::from([(
            u32::MAX,
            benthic_default_asset_converter::default_texture_path(),
        )]);
    };

    let mut entries = Vec::with_capacity(textures.faces.len() + 1);
    entries.push((u32::MAX, textures.default.texture_id));
    entries.extend(
        textures
            .faces
            .iter()
            .map(|(&face, entry)| (face, entry.texture_id)),
    );

    let futures = entries.into_iter().map(|(face, texture_id)| {
        let addr = addr.clone();
        let hint = hint.clone();
        async move {
            let result = resolve_asset(addr, AssetKey::Texture(texture_id), hint).await;
            (face, result)
        }
    });

    let results = join_all(futures).await;
    let mut paths = HashMap::new();
    for (face, result) in results {
        match result {
            Ok(path) => {
                paths.insert(face, path);
            }
            Err(_) => {
                paths.insert(
                    face,
                    benthic_default_asset_converter::default_texture_path(),
                );
            }
        }
    }
    paths
}

pub async fn face_pbr_materials(
    addr: &actix::Addr<SessionActor>,
    materials: &Option<metaverse_messages::udp::object::object_update::MaterialsData>,
    hint: PriorityHint,
) -> HashMap<u32, PathBuf> {
    let Some(materials) = materials else {
        return HashMap::new();
    };
    let futures = materials.faces.iter().map(|(face, material_id)| {
        let addr = addr.clone();
        let face = *face;
        let material_id = *material_id;
        let hint = hint.clone();
        async move {
            let result = resolve_asset(addr, AssetKey::Material(material_id), hint).await;
            (face as u32, result)
        }
    });

    let results = join_all(futures).await;
    let mut paths = HashMap::new();
    for (face, result) in results {
        match result {
            Ok(path) => {
                paths.insert(face, path);
            }
            Err(e) => {
                error!("Texture download failed for face {face}: {e}");
                paths.insert(
                    face,
                    benthic_default_asset_converter::default_texture_path(),
                );
            }
        }
    }
    paths
}
