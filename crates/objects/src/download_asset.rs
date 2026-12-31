use crate::errors::DownloadError;
use benthic_default_asset_converter::default_texture_path;
use benthic_protocol::session::rate_limiter::RateLimiter;
use benthic_protocol::session::storage::{BenthicDirs, cache_enabled};
use benthic_protocol::session::types::{BlockSpan, LodTier};
use image::{ImageBuffer, Luma, Rgb, Rgba};
use j2k::{J2kDecoder, J2kScratchPool, J2kSrgb8Layout, PixelFormat, Rect};
use metaverse_messages::utils::object_types::ObjectType;
use metaverse_messages::utils::texture_entry::TextureEntries;
use reqwest::Client;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

/// Sends a call to the ViewerAsset endpoint to retrieve the object
///
/// http://[UUID OF VIEWERASSET ENDPOINT]?[OBJECT TYPE]_id=[ASSET ID]
/// for example
/// http://da4b15ea-1d97-4140-afe3-2dd1ce5560710000?bodypart_id=da4b15ea-1d97-4140-afe3-2dd1ce5560710000
/// On success, returns the raw bytes downloaded from the endpoint.
///
/// #Parameters
/// - `asset_type`: Asset type used to construct the viewerasset request, such as "texture", or "mesh"
/// - `asset_id` : ID of the asset to retrieve
/// - `server_endpoint`: URL of the capability endpoint to make the request on
/// - `client`: The HTTP client to make the request on
/// - `rate_limiter`: The rate limiter to prevent excessive requests
///
/// #Errors
/// - returns ['DownloadError'] if the request fails.
pub async fn download_asset(
    asset_type: String,
    asset_id: Uuid,
    server_endpoint: &str,
    client: reqwest::Client,
    rate_limiter: Arc<RateLimiter>,
    range: Option<BlockSpan>,
) -> Result<bytes::Bytes, DownloadError> {
    rate_limiter.acquire().await;

    let url = format!(
        "{}/?{}_id={}",
        server_endpoint.trim_end_matches('/'),
        asset_type,
        asset_id
    );

    let mut req = client.get(&url);
    if let Some(r) = range
        && let Some(header) = r.header_value()
    {
        req = req.header("Range", header);
    }

    let response = req.send().await?;
    let status = response.status();

    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(DownloadError::NotFound { url });
    }

    // 200 = server ignored Range and sent the whole body; 206 = server
    // honored Range. Anything else non-2xx is an error.
    if !status.is_success() {
        return Err(DownloadError::HttpStatus {
            status: status.as_u16(),
            url,
        });
    }

    let body = response.bytes().await?;

    if body.is_empty() {
        return Err(DownloadError::EmptyBody {
            status: status.as_u16(),
            url,
            headers: vec![],
        });
    }

    // If the server returned 200 (ignored Range), slice client-side.
    // If 206, the server already sliced — return as-is.
    if let Some(r) = range {
        if status == reqwest::StatusCode::OK {
            let sliced = r.slice(&body);
            if sliced.len() != r.size {
                return Err(DownloadError::EmptyBody {
                    status: status.as_u16(),
                    url,
                    headers: vec![],
                });
            }
            return Ok(bytes::Bytes::copy_from_slice(sliced));
        }
    }

    Ok(body)
}

pub async fn download_mesh_manifest(
    asset_id: Uuid,
    server_endpoint: &str,
    out_path: &PathBuf,
    client: reqwest::Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<(), DownloadError> {
    // retrieve just the first 4kb of the data to retrieve the manifest
    let bytes = download_asset(
        ObjectType::Mesh.to_string(),
        asset_id,
        server_endpoint,
        client,
        rate_limiter,
        Some(BlockSpan {
            offset: 0,
            size: 4096,
        }),
    )
    .await?;

    tokio::fs::write(&out_path, bytes).await?;
    Ok(())
}

pub async fn download_mesh_skin(
    asset_id: Uuid,
    span: BlockSpan,
    server_endpoint: &str,
    out_path: &PathBuf,
    client: Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<(), DownloadError> {
    let bytes = download_asset(
        ObjectType::Mesh.to_string(),
        asset_id,
        server_endpoint,
        client,
        rate_limiter,
        Some(span),
    )
    .await?;

    tokio::fs::write(&out_path, bytes).await?;
    Ok(())
}

pub async fn download_mesh_lod(
    asset_id: Uuid,
    tier: LodTier,
    span: BlockSpan,
    server_endpoint: &str,
    out_path: &PathBuf,
    client: Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<(), DownloadError> {
    let bytes = download_asset(
        ObjectType::Mesh.to_string(),
        asset_id,
        server_endpoint,
        client,
        rate_limiter,
        Some(span),
    )
    .await?;

    tokio::fs::write(&out_path, bytes).await?;
    Ok(())
}

/// Downloads a mesh and writes the raw bytes to disk
///
/// # Parameters
/// - `asset_id`: The asset ID of the mesh to receive
/// - `server_endpoint`: the server endpoint URL to send the request to
/// - `out_path`: The path to store the resulting bytes
/// - `client`: The HTTP client to make the request on
/// - `rate_limiter`: The rate limiter to prevent excessive requests
///
/// #Errors
/// - returns ['DownloadError'] if the request fails.
///
/// # Side Effects
/// [Storage: Filesystem]
pub async fn download_mesh(
    asset_id: Uuid,
    server_endpoint: &str,
    out_path: &PathBuf,
    client: Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<(), DownloadError> {
    let bytes = download_asset(
        ObjectType::Mesh.to_string(),
        asset_id,
        server_endpoint,
        client,
        rate_limiter,
        None,
    )
    .await?;

    tokio::fs::write(&out_path, bytes).await?;
    Ok(())
}

/// Downloads a material and writes the raw bytes to disk
///
/// # Parameters
/// - `asset_id`: The asset ID of the mesh to receive
/// - `server_endpoint`: the server endpoint URL to send the request to
/// - `out_path`: The path to store the resulting bytes
/// - `client`: The HTTP client to make the request on
/// - `rate_limiter`: The rate limiter to prevent excessive requests
///
/// #Errors
/// - returns ['DownloadError'] if the request fails.
///
/// # Side Effects
/// [Storage: Filesystem]
pub async fn download_material(
    asset_id: Uuid,
    server_endpoint: &str,
    out_path: &PathBuf,
    client: Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<(), DownloadError> {
    let bytes = download_asset(
        ObjectType::Material.to_string(),
        asset_id,
        server_endpoint,
        client,
        rate_limiter,
        None,
    )
    .await?;

    tokio::fs::write(&out_path, bytes).await?;
    Ok(())
}

/// Downloads an object's data and writes the raw bytes to disk
///
/// # Parameters
/// - `asset_id`: The asset ID of the mesh to receive
/// - `server_endpoint`: the server endpoint URL to send the request to
/// - `out_path`: The path to store the resulting bytes
/// - `client`: The HTTP client to make the request on
/// - `rate_limiter`: The rate limiter to prevent excessive requests
///
/// #Errors
/// - returns ['DownloadError'] if the request fails.
///
/// # Side Effects
/// [Storage: Filesystem]
pub async fn download_object(
    asset_id: Uuid,
    server_endpoint: &str,
    out_path: &PathBuf,
    client: Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<(), DownloadError> {
    let bytes = download_asset(
        ObjectType::Object.to_string(),
        asset_id,
        server_endpoint,
        client,
        rate_limiter,
        None,
    )
    .await?;

    tokio::fs::write(&out_path, bytes).await?;
    Ok(())
}

/// Retrieves and parses a texture from the capability endpoint.
///
/// This converts the retrieved JPEG2000 data into a regular PNG. This is necessary due to extremely
/// limited JPEG2K support pretty much everywhere.
///
/// #Parameters
/// - `asset_id`: The asset ID of the texture to retrieve
/// - `server_endpoint`: The server endpoint URL to send the request to
/// - `out_path`: The path to store the resulting image
/// - `client`: The HTTP client to make the request on
/// - `rate_limiter`: The rate limiter to prevent excessive requests
///
/// #Errors
/// - returns [DownloadError] if the asset download fails, or the image cannot be decoded.
///
/// # Side Effects
/// [Storage: Filesystem]

pub async fn download_sculpt_texture(
    asset_id: Uuid,
    server_endpoint: &str,
    out_path: &Path,
    client: Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<(), DownloadError> {
    if out_path.exists() && cache_enabled() {
        return Ok(());
    }
    let tex = &download_asset(
        ObjectType::Texture.to_string(),
        asset_id,
        server_endpoint,
        client,
        rate_limiter,
        None,
    )
    .await?;

    let mut decoder = J2kDecoder::new(tex.as_ref())?;
    let (width, height) = decoder.info().dimensions;
    let image = decoder.decode_srgb8()?;

    let data = image.data().to_vec();
    match image.layout() {
        J2kSrgb8Layout::Gray => {
            let buf: ImageBuffer<Luma<u8>, _> = ImageBuffer::from_raw(width, height, data)
                .ok_or(DownloadError::UnknownPixelFormatError {})?;
            buf.save(out_path)?;
        }
        J2kSrgb8Layout::Rgb => {
            let buf: ImageBuffer<Rgb<u8>, _> = ImageBuffer::from_raw(width, height, data)
                .ok_or(DownloadError::UnknownPixelFormatError {})?;
            buf.save(out_path)?;
        }
        J2kSrgb8Layout::Rgba => {
            let buf: ImageBuffer<Rgba<u8>, _> = ImageBuffer::from_raw(width, height, data)
                .ok_or(DownloadError::UnknownPixelFormatError {})?;
            buf.save(out_path)?;
        }
        _ => return Err(DownloadError::UnknownPixelFormatError {}),
    }

    Ok(())
}

pub struct DecodedDiscardLevel {
    pub level: u8,
    pub width: u32,
    pub height: u32,
    pub full_width: u32,
    pub full_height: u32,
    pub layout: j2k::J2kSrgb8Layout,
    pub pixels: Vec<u8>,
    pub codestream: bytes::Bytes,
}

pub struct TextureHeader {
    pub full_width: u32,
    pub full_height: u32,
    pub total_levels: u8,
}

fn initial_prefix_for_level(level: u8, total_levels: u8) -> usize {
    let reduction = total_levels.saturating_sub(level);
    match reduction {
        0 => 16 * 1024,
        1 => 44 * 1024,
        2 => 172 * 1024,
        _ => 512 * 1024,
    }
}

pub async fn download_texture_header(
    asset_id: Uuid,
    server_endpoint: &str,
    client: Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<(TextureHeader, bytes::Bytes, Option<DecodedDiscardLevel>), DownloadError> {
    let tex = download_asset(
        ObjectType::Texture.to_string(),
        asset_id,
        server_endpoint,
        client,
        rate_limiter,
        Some(BlockSpan {
            offset: 0,
            size: 16 * 1024,
        }),
    )
    .await?;

    let mut decoder = J2kDecoder::new(tex.as_ref())?;
    let (full_width, full_height) = decoder.info().dimensions;
    let total_levels = decoder.info().resolution_levels;

    let header = TextureHeader {
        full_width,
        full_height,
        total_levels,
    };

    let reduction = total_levels.saturating_sub(1).saturating_sub(0);
    if let Some(level0) = try_decode_level(&mut decoder, 0, reduction, &tex) {
        return Ok((header, tex, Some(level0)));
    }

    Ok((header, tex, None))
}

fn try_decode_level(
    decoder: &mut J2kDecoder<'_>,
    level: u8,
    reduction: u8,
    tex: &bytes::Bytes,
) -> Option<DecodedDiscardLevel> {
    let (full_width, full_height) = decoder.info().dimensions;
    let mut scratch = J2kScratchPool::new();
    let plan = decoder
        .region_decode_plan(
            PixelFormat::Rgba8,
            Rect {
                x: 0,
                y: 0,
                w: full_width,
                h: full_height,
            },
            reduction,
        )
        .ok()?;

    let mut pixels = vec![0_u8; plan.buffer_bytes];
    decoder
        .decode_region_scaled_pow2_into(
            &mut scratch,
            &mut pixels,
            plan.row_bytes,
            PixelFormat::Rgba8,
            Rect {
                x: 0,
                y: 0,
                w: full_width,
                h: full_height,
            },
            plan.reduction_levels,
        )
        .ok()?;

    let scale = 1u32 << reduction;
    let width = (full_width + scale - 1) / scale;
    let height = (full_height + scale - 1) / scale;

    Some(DecodedDiscardLevel {
        level,
        width,
        height,
        full_width,
        full_height,
        layout: J2kSrgb8Layout::Rgba,
        pixels,
        codestream: tex.clone(),
    })
}

pub async fn download_texture_discard_level(
    asset_id: Uuid,
    level: u8,
    total_levels: u8,
    existing_prefix: Option<bytes::Bytes>,
    server_endpoint: &str,
    client: Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<DecodedDiscardLevel, DownloadError> {
    let reduction = total_levels.saturating_sub(1).saturating_sub(level);
    let initial_size = initial_prefix_for_level(level, total_levels);
    let mut prefix_len = existing_prefix
        .as_ref()
        .map_or(initial_size, |b| b.len().max(initial_size));
    let max_prefix: usize = 8 * 1024 * 1024;

    loop {
        let tex = if let Some(ref existing) = existing_prefix {
            if prefix_len <= existing.len() {
                existing.clone()
            } else {
                let extension = download_asset(
                    ObjectType::Texture.to_string(),
                    asset_id,
                    server_endpoint,
                    client.clone(),
                    rate_limiter.clone(),
                    Some(BlockSpan {
                        offset: existing.len(),
                        size: prefix_len - existing.len(),
                    }),
                )
                .await?;

                let mut combined = Vec::with_capacity(existing.len() + extension.len());
                combined.extend_from_slice(existing);
                combined.extend_from_slice(&extension);
                bytes::Bytes::from(combined)
            }
        } else {
            download_asset(
                ObjectType::Texture.to_string(),
                asset_id,
                server_endpoint,
                client.clone(),
                rate_limiter.clone(),
                Some(BlockSpan {
                    offset: 0,
                    size: prefix_len,
                }),
            )
            .await?
        };

        let mut decoder = J2kDecoder::new(tex.as_ref())?;
        if let Some(decoded) = try_decode_level(&mut decoder, level, reduction, &tex) {
            return Ok(decoded);
        }

        if prefix_len >= max_prefix {
            return Err(DownloadError::EmptyBody {
                status: 206,
                url: String::new(),
                headers: vec![],
            });
        }
        prefix_len *= 2;
    }
}

pub async fn download_texture_base(
    asset_id: Uuid,
    server_endpoint: &str,
    client: Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<(TextureHeader, DecodedDiscardLevel), DownloadError> {
    let (header, prefix, maybe_level0) = download_texture_header(
        asset_id,
        server_endpoint,
        client.clone(),
        rate_limiter.clone(),
    )
    .await?;

    if let Some(level0) = maybe_level0 {
        return Ok((header, level0));
    }

    let level0 = download_texture_discard_level(
        asset_id,
        0,
        header.total_levels,
        Some(prefix),
        server_endpoint,
        client,
        rate_limiter,
    )
    .await?;

    Ok((header, level0))
}
/// Retrieves per-face textures from the capabiilty endpoint.
///
/// Returns a hashmap linking the u32 face id to its texture's path on disk.
///
/// #Parameters
/// - `out_dir`: Path of the directory on disk to store the downloaded textures
/// - `texture`: TextureEntries object that contains the per-face texture information. If this is
///   None, the only value added will be the default texture to the default path.
/// - `server_endpoint`: URL of the capability endpoint to request
/// - `client`: The HTTP client to make the request on
/// - `rate_limiter`: The rate limiter to prevent excessive requests
///
/// #Errors
/// - Returns [DownloadError] if downloads fail
///
/// # Side Effects
/// [Storage: Filesystem]
pub async fn download_face_textures(
    dirs: &BenthicDirs,
    texture: &Option<TextureEntries>,
    server_endpoint: &str,
    client: Client,
    rate_limiter: Arc<RateLimiter>,
) -> Result<HashMap<u32, PathBuf>, DownloadError> {
    dirs.ensure_textures_dir()?;

    let mut paths = HashMap::new();

    let Some(texture) = texture else {
        paths.insert(u32::MAX, default_texture_path());
        return Ok(paths);
    };

    let download = |texture_id: Uuid| {
        let texture_path = dirs.ktx2_texture_file(texture_id, 0);
        let server_endpoint = server_endpoint.to_owned();
        let client = client.clone();
        let rate_limiter = rate_limiter.clone();

        async move {
            match download_texture_base(texture_id, &server_endpoint, client, rate_limiter).await {
                Ok((_header, _level0)) => Ok(texture_path),
                Err(DownloadError::NotFound { .. }) => Ok(default_texture_path()),
                Err(e) => Err(e),
            }
        }
    };

    let default_path = download(texture.default.texture_id).await?;
    paths.insert(u32::MAX, default_path);

    for (&face_index, face) in &texture.faces {
        let path = download(face.texture_id).await?;
        paths.insert(face_index, path);
    }

    Ok(paths)
}
