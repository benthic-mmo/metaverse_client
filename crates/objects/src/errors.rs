use benthic_protocol::errors::ProtocolSessionError;
use j2k::J2kError;
use metaverse_mesh::errors::MetaverseMeshError;
use metaverse_messages::{errors::ParseError, http::capabilities::Capability};
use metaverse_store::errors::InventoryError;
use std::error::Error;
use uuid::Uuid;

use crate::errors;

/// Errors that can occur when building meshes for metaverse assets
#[derive(Debug, thiserror::Error)]
pub enum MeshBuildError {
    /// Wrapper for SerdeErrors created when building meshes
    #[error("Serde Errror: {0}")]
    SerdeError(#[from] serde_json::Error),

    /// Wrapper for IO errors created when building meshes
    #[error("Serde Error: {0}")]
    IOError(#[from] std::io::Error),

    /// Mesh could not be generated
    #[error("Mesh Error: {0}")]
    MeshError(#[from] MetaverseMeshError),

    /// An inventory operation failed
    #[error("Inventory error: {0}")]
    InventoryError(#[from] InventoryError),

    /// A session operation failed
    #[error("Session Error: {0}")]
    SessionError(#[from] ProtocolSessionError),

    /// A mesh failed to parse
    #[error("Failed to parse mesh: {0}")]
    ParseError(#[from] metaverse_messages::errors::ParseError),

    /// An object failed to download
    #[error("Failed to download: {0}")]
    DownloadError(#[from] DownloadError),

    /// Avatar contained no data. This should never happen.
    #[error("Avatar data is empty. This should never happen and is a bug.")]
    EmptyAvatarData,

    /// Avatar not found in session. This should never happen and is a bug.
    #[error("Avatar: {agent} not found in session. This should never happen, and is a bug.")]
    AvatarNotFound {
        /// Agent ID of the missing avatar
        /// TODO: this should be an AgentId and not an untyped UUID
        agent: Uuid,
    },
}

/// Errors that can occur when downloading assets from the endpoint  
#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("Optimization actor unavailable")]
    OptimizerUnavailable,

    #[error("Optimizer channel error: {error}")]
    OptimizerChannelError { error: String },

    #[error("Optimization failed: {error}")]
    OptimizerFailed { error: String },

    /// KTXT2 encoding failed
    #[error("KTX encoding failed: {0}")]
    Ktx(#[from] ktx::ErrorCode),

    /// Deserialization failed
    #[error("Deserialize error {0}")]
    Deserialize(String),

    /// Capability isn't present to download from
    #[error("Capbility missing: {capability}")]
    CapabilityNotPresent {
        /// Capability that is not present
        capability: Capability,
    },

    /// Parsing a material failed
    #[error("Material parse failed: {0}")]
    MaterialParse(#[from] benthic_protocol::errors::ProtocolParseError),

    /// Asset dependency resolution failed
    #[error("Asset dependency resolution failed: {0}")]
    DependencyFailure(String),

    /// Response body was empty
    #[error("Empty response body: status={status}, url={url}, headers={headers:?}")]
    EmptyBody {
        /// status code of the response
        status: u16,
        /// URL of the response
        url: String,
        /// Headers associated with the empty response
        headers: Vec<(String, String)>,
    },

    /// Asset was not found at url
    #[error("Asset not found: 404 at url={url}")]
    NotFound {
        /// URL of the missing asset
        url: String,
    },

    /// Other HTTP status faiure
    #[error("Asset request failed: HTTP {status}, url={url}")]
    HttpStatus {
        /// Status code of the failed http request
        status: u16,
        /// URL of the failed http request
        url: String,
    },

    /// Object contained no SceneGroup
    #[error("Object contained no SceneGroup: {error}")]
    SceneGroupNotPresent {
        /// IO error of the failed scenegroup
        error: std::io::Error,
    },

    /// A session operation failed
    #[error("Session error: {0}")]
    SessionError(#[from] ProtocolSessionError),

    /// An inventory operation failed
    #[error("Inventory error: {0}")]
    InventoryError(#[from] InventoryError),

    /// An IO operation failed
    #[error("IO Error: {0}")]
    IOError(#[from] std::io::Error),

    /// An asset failed to parse
    #[error("Parse Error: {0}")]
    ParseError(#[from] ParseError),

    /// Parsing LLSD failed. Wraps serde_llsd_benthic's ParseErrors
    #[error("Parse Error:{0}")]
    BenthicLLSDParseError(#[from] serde_llsd_benthic::errors::ParseError),

    /// An image failed to parse beacuse of an unknown pixel
    #[error("Unknown Pixel Format")]
    UnknownPixelFormatError {},

    /// A JPEG2000 failure
    #[error("Jpeg2k error:")]
    Jpeg2kError(#[from] J2kError),

    /// An image failed to parse
    #[error("ImageError:")]
    ImageError(#[from] image::ImageError),

    /// Objects that fail to download but should be retried get handled as a Retryable download error.
    #[error("Retryable Error: {error}")]
    Retryable {
        #[source]
        /// The error that can be retried
        error: Box<DownloadError>,

        /// A specific clag to classify this failure as a local network overload error, instead of a
        /// network error happening on the wire, from the server.
        network_overloaded: bool,
    },

    /// Objects that fail to download permanently (like a 404) get handled as unrecoverable downlod
    /// errors
    #[error("Unrecoverable Download Error: {error}")]
    Unrecoverable {
        #[source]
        /// the error that cannot be retried
        error: reqwest::Error,
    },

    /// Send request error
    #[error("Object download failed: {error}")]
    ObjectError {
        #[source]
        /// reqwest error that failed
        error: reqwest::Error,
    },

    /// Textures that fail to download get handled as Retryable or Unrecoverable.
    /// This identifies which texture failures cannot be re-attempted.
    #[error("Texture download failed: {error}")]
    TextureError {
        #[source]
        /// Texture download error for the failure
        error: Box<DownloadError>,
    },

    /// Error for handling unimplemented features
    /// One day this will be gone...
    #[error("Feature not implemented: {feature}")]
    Unimplemented {
        /// String describing the unimplemented feature
        feature: String,
    },

    /// Errors coming from the metaverse mesh crate
    #[error("Metaverse Mesh Error: {0}")]
    MetaverseMeshError(#[from] MetaverseMeshError),

    /// this failure is trigered when a download is in progress, but the sender has disappeared.
    #[error("Filesystem faiure {error}")]
    FileSystemError {
        /// Wrapped ProtocolSessionError
        error: ProtocolSessionError,
    },

    /// Missing capabiliy endpoint
    #[error("Endpoint missing")]
    MissingEndpoint,
}
/// This converts SendRequestErrors to REtryable or Unrecoverable errors.
/// If it is a connect error, or a timeout error, it is retryable. re-queue, and try again.
/// If it is any other kind of error, it is unrecoverable.
impl From<reqwest::Error> for DownloadError {
    fn from(error: reqwest::Error) -> Self {
        if error.is_connect() {
            // this appears when the network is flooded.
            // these retries should be handled differently.
            let mut network_overloaded = false;
            let mut source: Option<&(dyn std::error::Error + 'static)> = error.source();
            while let Some(e) = source {
                if let Some(io) = e.downcast_ref::<std::io::Error>() {
                    network_overloaded = io.kind() == std::io::ErrorKind::HostUnreachable;
                    break;
                }
                source = e.source();
            }

            DownloadError::Retryable {
                error: Box::new(DownloadError::ObjectError { error }),
                network_overloaded,
            }
        } else if error.is_timeout() {
            DownloadError::Retryable {
                error: Box::new(DownloadError::ObjectError { error }),
                network_overloaded: false,
            }
        } else {
            DownloadError::Unrecoverable { error }
        }
    }
}

/// Errors that can arise from object updates
#[derive(Debug, thiserror::Error)]
pub enum ObjectUpdateError {
    /// An inventory operation failed
    #[error("Inventory error: {0}")]
    InventoryError(#[from] InventoryError),

    /// Wrapper for bincode decode errors
    #[error("Bincode error: {0}")]
    BincodeError(#[from] bincode::error::DecodeError),

    /// A session operation failed
    #[error("Session error: {0}")]
    SessionError(#[from] ProtocolSessionError),

    /// An object of unknown type was parsed
    #[error("Unknown Object Type: {object_type}")]
    UnknownObjectError {
        /// the type of the object that failed to parse
        object_type: String,
    },

    /// Error for handling unmplimented features
    #[error("{feature} is not yet implemented")]
    Unimplemented {
        /// a string describing the unimplemented feature
        feature: String,
    },

    /// Object failed to parse using Serde
    #[error("Serde error: {0}")]
    SerdeError(#[from] serde_json::Error),

    /// An IO error happened
    #[error("IO error: {0}")]
    IOError(#[from] std::io::Error),

    /// There was an error when handing a mesh
    #[error("Mesh error: {0}")]
    MeshError(#[from] Box<dyn std::error::Error>),

    /// An error from the metaverse mesh crate
    #[error("Metaverse Mesh error: {0}")]
    MetaverseMeshError(#[from] metaverse_mesh::errors::MetaverseMeshError),

    /// A download failed
    #[error("Download Error: {0}")]
    DownloadError(#[from] errors::DownloadError),

    /// An image faile to handle
    #[error("ImageError: {0}")]
    ImageError(#[from] image::ImageError),

    /// A mesh is too small to create geometry
    #[error("Mesh is too small to create geometry")]
    MeshTooSmall,
}
