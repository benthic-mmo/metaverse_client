use crate::actors::SessionActor;
use crate::session::RetryMessage;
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
use log::{error, warn};
use metaverse_messages::http::capabilities::Capability;
use metaverse_messages::udp::object::util::PBRMaterial;
use metaverse_objects::download_asset::download_material;
use metaverse_objects::download_asset::download_mesh;
use metaverse_objects::download_asset::download_mesh_lod;
use metaverse_objects::download_asset::download_mesh_manifest;
use metaverse_objects::download_asset::download_mesh_skin;
use metaverse_objects::download_asset::download_texture;
use metaverse_objects::errors::DownloadError;
use metaverse_store::errors::InventoryError;
use priority_queue::PriorityQueue;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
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

#[derive(Eq, Ord, PartialEq, PartialOrd)]
pub struct QueueItem {
    pub entry: PriorityEntry,
    pub asset_path: PathBuf,
    pub retry_count: u32,
    pub enqueued_at: Instant,
}

pub struct AssetQueue {
    heap: Mutex<PriorityQueue<AssetKey, QueueItem>>,
    inflight: Mutex<HashMap<AssetKey, watch::Sender<DownloadState>>>,
    wake: Notify,
    max_concurrent: usize,
    next_seq: AtomicU64,
}

impl AssetQueue {
    pub fn new(max_concurrent: usize) -> Arc<Self> {
        Arc::new(Self {
            heap: Mutex::new(PriorityQueue::new()),
            inflight: Mutex::new(HashMap::new()),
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
    ) -> watch::Receiver<DownloadState> {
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
                    retry_count: 0,
                    enqueued_at: Instant::now(),
                },
            );
            if let Some(old) = old {
                debug_assert!(false, "heap already contained {key:?} with no inflight tx");
                if old.entry > entry {
                    heap.change_priority(&key, old);
                }
                drop(heap);
                self.inflight.lock().await.remove(&key);
                return watch::channel(DownloadState::Failed(
                    "internal: heap/inflight desync".into(),
                ))
                .1;
            }
        }

        self.wake.notify_one();
        rx
    }

    pub async fn bump(&self, key: &AssetKey, new_entry: PriorityEntry) {
        let mut heap = self.heap.lock().await;
        if let Some((_, item)) = heap.get(key) {
            if new_entry > item.entry {
                let retry_count = item.retry_count;
                let enqueued_at = item.enqueued_at;
                let asset_path = item.asset_path.clone();
                heap.change_priority(
                    key,
                    QueueItem {
                        entry: new_entry,
                        asset_path,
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
                let retry_count = item.retry_count;
                let enqueued_at = item.enqueued_at;
                let asset_path = item.asset_path.clone();
                heap.change_priority(
                    &key,
                    QueueItem {
                        entry,
                        asset_path,
                        retry_count,
                        enqueued_at,
                    },
                );
            }
        }
    }

    pub async fn complete(&self, key: &AssetKey, path: PathBuf) {
        self.heap.lock().await.remove(key);
        let tx = self.inflight.lock().await.remove(key);
        if let Some(tx) = tx {
            let _ = tx.send(DownloadState::Complete(path));
        }
    }

    pub async fn fail(&self, key: &AssetKey, err: String) {
        self.heap.lock().await.remove(key);
        let tx = self.inflight.lock().await.remove(key);
        if let Some(tx) = tx {
            let _ = tx.send(DownloadState::Failed(err));
        }
    }

    pub async fn requeue(&self, key: AssetKey, item: QueueItem, backoff: Duration) {
        tokio::time::sleep(backoff).await;
        self.heap.lock().await.push(key, item);
        self.wake.notify_one();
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
            dirs.ensure_textures_dir()?;
            Ok(dirs.texture_file(*id))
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
}

async fn run_download(
    queue: Arc<AssetQueue>,
    addr: actix::Addr<SessionActor>,
    key: AssetKey,
    item: QueueItem,
) {
    let Some(deps) = addr.send(GetDownloadDeps).await.ok().flatten() else {
        queue.requeue(key, item, Duration::from_secs(1)).await;
        return;
    };

    enum Outcome {
        Ok(PathBuf),
        Retryable { network_overloaded: bool },
        Fatal(String),
    }

    let outcome = match perform_download(&key, &item.asset_path, &deps).await {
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

        AssetKey::Texture(id) => {
            download_texture(
                *id,
                &deps.endpoint,
                asset_path,
                deps.http_client.clone(),
                deps.rate_limiter.clone(),
            )
            .await?;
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

            // Material can reference its own textures; resolve them through
            // the queue (dedupe + prioritise).
            let bytes = tokio::fs::read(asset_path)
                .await
                .map_err(|e| DownloadError::FileSystemError { error: e.into() })?;
            let material_data = serde_llsd_benthic::auto_from_bytes(&bytes)?;
            let material = PBRMaterial::from_llsd(material_data)?;

            let texture_ids: HashSet<Uuid> = material
                .image_uris()
                .filter_map(|uri| Uuid::parse_str(uri).ok())
                .collect();

            // TODO: pass the actor addr to recurse through resolve_asset.
            // Currently the material's textures are not resolved here because
            // this function has no `Addr<SessionActor>`. Either thread the
            // addr through `perform_download` or resolve the textures before
            // returning from `run_download`.
            let _ = texture_ids;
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

    fn handle(&mut self, msg: GetAsset, ctx: &mut Self::Context) -> Self::Result {
        if self.permanent_failures.contains(&msg.key) {
            return Box::pin(async { Err("Asset is in permanent failures list".to_string()) });
        }

        let queue = Arc::clone(&self.asset_queue);
        let dirs = self.session_context.dirs.clone();

        // get the current agent position for determining download priority
        // TODO: this should later be changed to the current camera position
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

            // determine the distance of the object from the avatar
            let distance_m = match (msg.hint.object_position, agent_position) {
                (Some(obj), Some(agent)) => {
                    let dx = obj[0] - agent[0];
                    let dy = obj[1] - agent[1];
                    let dz = obj[2] - agent[2];
                    Some((dx * dx + dy * dy + dz * dz).sqrt())
                }
                _ => None,
            };

            // create a new queue entry, with the set priority
            let entry = PriorityEntry::new(
                &msg.key,
                distance_m,
                msg.hint.dependency_boost,
                queue.next_seq(),
            );
            let rx = queue.enqueue(msg.key, entry, asset_path).await;
            // update and say that the asset is pending
            Ok(AssetRequest::Pending(rx))
        })
    }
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
    fn handle(&mut self, _msg: GetDownloadDeps, _ctx: &mut Self::Context) -> Self::Result {
        let endpoint = self
            .session
            .as_ref()
            .and_then(|s| s.capability_urls.get(&Capability::ViewerAsset).cloned())?;
        Some(DownloadDeps {
            http_client: self.http_client.clone(),
            rate_limiter: self.rate_limiter.clone(),
            endpoint,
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

/// Textures for the faces of an object, with default fallback.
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

/// PBR materials for the faces of an object.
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
