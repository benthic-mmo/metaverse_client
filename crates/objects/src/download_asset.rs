use crate::errors::DownloadError;
use benthic_default_asset_converter::default_texture_path;
use benthic_protocol::session::rate_limiter::RateLimiter;
use benthic_protocol::session::storage::{BenthicDirs, cache_enabled};
use benthic_protocol::session::types::{BlockSpan, LodTier};
use image::{DynamicImage, ImageBuffer, Luma, LumaA, Rgb, Rgba};
use jpeg2k::{Image, ImagePixelData};
use metaverse_messages::utils::object_types::ObjectType;
use metaverse_messages::utils::texture_entry::TextureEntries;
use reqwest::{Client, StatusCode};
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
pub async fn download_texture(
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
    let img = Image::from_bytes(tex)?;
    let pixels = img.get_pixels(None)?;

    let output = match pixels.data {
        ImagePixelData::L8(data) => {
            ImageBuffer::<Luma<u8>, _>::from_raw(pixels.width, pixels.height, data)
                .map(DynamicImage::ImageLuma8)
                .unwrap()
        }
        ImagePixelData::La8(data) => {
            ImageBuffer::<LumaA<u8>, _>::from_raw(pixels.width, pixels.height, data)
                .map(DynamicImage::ImageLumaA8)
                .unwrap()
        }
        ImagePixelData::Rgb8(data) => {
            ImageBuffer::<Rgb<u8>, _>::from_raw(pixels.width, pixels.height, data)
                .map(DynamicImage::ImageRgb8)
                .unwrap()
        }
        ImagePixelData::Rgba8(data) => {
            ImageBuffer::<Rgba<u8>, _>::from_raw(pixels.width, pixels.height, data)
                .map(DynamicImage::ImageRgba8)
                .unwrap()
        }
        _ => return Err(DownloadError::UnknownPixelFormatError {}),
    };
    output.save(out_path)?;
    Ok(())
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
        let texture_path = dirs.texture_file(texture_id);
        let server_endpoint = server_endpoint.to_owned();
        let client = client.clone();
        let rate_limiter = rate_limiter.clone();

        async move {
            match download_texture(
                texture_id,
                &server_endpoint,
                &texture_path,
                client,
                rate_limiter,
            )
            .await
            {
                Ok(()) => Ok(texture_path),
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
