use crate::{
    udp::object::object_update::{ExtraParams, MaterialsData},
    utils::{object_types::ObjectType, path::PrimPath, texture_entry::TextureEntries},
};
use benthic_protocol::{
    avatar::types::AttachPoint, errors::ProtocolParseError, objects::types::TextureAnimation,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_llsd_benthic::LLSDValue;
use uuid::Uuid;

/// Provides a common interface for object update packets.
/// this unifies the ObjectUpdate and ObjectUpdateCompressed packets.
pub trait ObjectUpdateData {
    /// Returns the type of the object
    fn object_type(&self) -> ObjectType;
    /// Returns the object's global id
    fn full_id(&self) -> Uuid;
    /// Returns the u32 scene-local parent ID.
    /// Objects without parents will return None
    fn parent_id(&self) -> Option<u32>;
    /// Returns the u32 scene-local ID
    fn local_id(&self) -> u32;
    /// Returns the name value string of the object.
    /// Not necessarily a name. This string can contain extra parameters used for attachments.
    fn name_value(&self) -> Option<String>;
    /// Returns the position of the object in space
    fn position(&self) -> Vec3;
    /// Returns the rotation of the object
    fn rotation(&self) -> Quat;
    /// Returns the scale of the object
    fn scale(&self) -> Vec3;
    /// Returns te texture entry data of the object.
    /// Objects without textures will return None
    fn texture(&self) -> &Option<TextureEntries>;
    /// Returns the crc of the object
    fn crc(&self) -> u32;
    /// Returns the extra parameter data of the object
    /// Objects without extra params will return None
    fn extra_params(&self) -> Option<Vec<ExtraParams>>;
    /// Returns the sculpt path of the object
    /// Objects without sculpt information will return None
    fn sculpt_path(&self) -> Option<PrimPath>;
    /// Returns the texture animation data of the object
    /// Objects without texture animation data will return None
    fn texture_animation(&self) -> Option<TextureAnimation>;
    /// Returns the pbr materials of an object
    /// Objects without PBR materials will return None
    fn pbr_materials(&self) -> Option<MaterialsData>;
    /// Returns the attachment point that the object is attached to
    fn attachment_state(&self) -> AttachPoint;
}

/// Physical Based Rendering material information.
/// PBR materials are based on the GLTF 2.0 spec
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PBRMaterial {
    /// material type identifier. "PBR" or a GLTF asset type string
    gltf_type: String,
    /// GLTF version
    version: String,
    /// PBR data for rending
    pbr_data: PBRData,
}
impl PBRMaterial {
    /// Parse PBR data from the retrieved LLSD
    pub fn from_llsd(data: LLSDValue) -> Result<PBRMaterial, ProtocolParseError> {
        if let Some(item) = data.as_map() {
            let gltf_type = match item.get("type") {
                Some(LLSDValue::String(gltf_type)) => gltf_type.to_string(),
                _ => {
                    return Err(ProtocolParseError::Message(
                        "Material has no GLTF type".to_string(),
                    ));
                }
            };
            let version = match item.get("version") {
                Some(LLSDValue::String(version)) => version.to_string(),
                _ => {
                    return Err(ProtocolParseError::Message(
                        "Material has no version".to_string(),
                    ));
                }
            };
            let pbr_data = match item.get("data") {
                Some(LLSDValue::String(json)) => {
                    serde_json::from_str::<PBRData>(json).map_err(|e| {
                        ProtocolParseError::Message(format!("Failed to deserialize PBR data: {e}"))
                    })?
                }
                _ => {
                    return Err(ProtocolParseError::Message(
                        "PBR data is not a JSON string".to_string(),
                    ));
                }
            };

            Ok(PBRMaterial {
                gltf_type,
                version,
                pbr_data,
            })
        } else {
            Err(ProtocolParseError::Message(
                "Failed to parse pbr material".to_string(),
            ))
        }
    }

    /// just retrieve the image URIs, to allow easy downloading
    pub fn image_uris(&self) -> impl Iterator<Item = &str> {
        self.pbr_data
            .images
            .iter()
            .filter_map(|image| image.uri.as_deref())
    }
}
/// This contains the PBR information for texturing, and displaying PBR materials
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PBRData {
    /// PBR asset data
    pub asset: PBRAsset,
    /// PBR images
    pub images: Vec<PBRImage>,
    /// Material definitons. Where the parameters like base color, metallic, etc live.
    pub materials: Vec<PBRMaterialDefinition>,
    /// Texture definitions to apply image textures to faces
    pub textures: Vec<PBRTexture>,
    /// List of extensions the material relies on but are not required to render
    #[serde(rename = "extensionsUsed")]
    pub extensions_used: Option<Vec<String>>,
    /// PBR extensions that must be supported to display
    #[serde(rename = "extensionsRequired")]
    pub extensions_required: Option<Vec<String>>,
    /// Extra information
    pub extras: Option<serde_json::Value>,
    /// GLTF Samplers array, currently unused
    pub samplers: Option<Vec<serde_json::Value>>,
    /// Index of the default scene. Included for completeness but material-only assets typically
    /// omit this.
    pub scene: Option<usize>,
}

/// PBR material metadata
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PBRAsset {
    /// GLTF spec associated with this material
    pub version: String,
    #[serde(rename = "minVersion")]
    /// Minimum GLTF version a consumer must support
    pub min_version: Option<String>,
    /// tool that generated the material
    pub generator: Option<String>,
    /// Copyright information for the material
    pub copyright: Option<String>,
}

/// A reference to an image on disk
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PBRImage {
    /// Path to image on disk
    pub uri: Option<String>,
    /// Name of the image
    pub name: Option<String>,
    /// MIME type of the image data, such as image/png or image/jpeg
    #[serde(rename = "mimeType")]
    pub mime_type: Option<String>,
    /// Index into the asset's buffer views where the image bytes live
    #[serde(rename = "bufferView")]
    pub buffer_view: Option<usize>,
}

/// This pairs an image with an optiaonal sampler. Material texture slots reference textures by
/// their index in PBRData::Textures.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PBRTexture {
    /// Index into PBRData::Images, supplying the texture's pixel data
    pub source: usize,
    /// Index into PBRData::Samplers, selecting wrap/filter behavior
    /// None means the default sampler applies
    pub sampler: Option<usize>,
    /// Human readable name for the texture
    pub name: Option<String>,
}

/// A PBR material definition, corresponding to an entry in the 'materials' array
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PBRMaterialDefinition {
    /// RGB emissive color. Default is 0,0,0
    #[serde(rename = "emissiveFactor")]
    pub emissive_factor: Option<[f32; 3]>,

    /// Texture supplying emissive color
    #[serde(rename = "emissiveTexture")]
    pub emissive_texture: Option<PBRTextureInfo>,

    /// tangent-space normal map
    #[serde(rename = "normalTexture")]
    pub normal_texture: Option<PBRTextureInfo>,

    /// Ambient occlusion texture
    #[serde(rename = "occlusionTexture")]
    pub occlusion_texture: Option<PBRTextureInfo>,

    /// The metallic-roughness parameter bock
    #[serde(rename = "pbrMetallicRoughness")]
    pub pbr_metallic_roughness: Option<PBRMetallicRoughness>,

    /// How alpha is interpreted.
    #[serde(rename = "alphaMode")]
    pub alpha_mode: Option<AlphaMode>,

    /// Alpha cutoff for when alphamode is mask
    #[serde(rename = "alphaCutoff")]
    pub alpha_cutoff: Option<f32>,

    /// Flag to determine if backfaces are rendered
    #[serde(rename = "doubleSided")]
    pub double_sided: Option<bool>,

    /// Human readable material name
    pub name: Option<String>,

    /// Viewer-specific overrides
    pub extras: Option<PBRExtras>,

    /// Miscellaneous GLTF extensions attached to the material
    pub extensions: Option<serde_json::Value>,
}

/// Viewer specific material overrides carried in the "extras" object
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PBRExtras {
    /// Forces the material to render opaque
    pub override_alpha_mode: Option<bool>,
    /// Forces the material to render double-sided
    pub override_double_sided: Option<bool>,
}

/// Texture information used by every material texture slot
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PBRTextureInfo {
    /// Index into PBRData::textures selecting the texture to sample
    pub index: usize,
    /// which UV set to sample from
    /// should default to 0
    #[serde(rename = "texCoord")]
    pub tex_coord: Option<usize>,
    /// Extensions on this texture
    /// KHR_texture_transform, for example
    pub extensions: Option<serde_json::Value>,
}

/// THe metallic-roughness parameter block
/// ommitted factors fall back to GLTF defaults
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PBRMetallicRoughness {
    /// Base color texture, multiplied by base_color_factor
    #[serde(rename = "baseColorTexture")]
    pub base_color_texture: Option<PBRTextureInfo>,

    /// Metallic texture information
    #[serde(rename = "metallicRoughnessTexture")]
    pub metallic_roughness_texture: Option<PBRTextureInfo>,

    /// Linear RGBA base color factor, multiplied with base color texture when present
    #[serde(rename = "baseColorFactor")]
    pub base_color_factor: Option<[f32; 4]>,

    /// How metallic an object is. Multiplied by the roughness
    #[serde(rename = "metallicFactor")]
    pub metallic_factor: Option<f32>,

    /// The roughness of an object. Multiplied by the metallic factor.
    #[serde(rename = "roughnessFactor")]
    pub roughness_factor: Option<f32>,
}

/// How alpha is interpreted when rending a material
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AlphaMode {
    /// The alpha is ignored, the material is fully opaque
    #[serde(rename = "OPAQUE")]
    Opaque,
    /// The alpha is treated as binary cutout. Fragments with an alpha below alpha_cutoff are
    /// discarded while others are fully opaque
    #[serde(rename = "MASK")]
    Mask,
    /// Alpha is blended with the background. Order dependent and sorted back to front by the renderer
    #[serde(rename = "BLEND")]
    Blend,
}
impl<'de> Deserialize<'de> for AlphaMode {
    fn deserialize<D>(d: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Ok(match String::deserialize(d)?.as_str() {
            "MASK" => AlphaMode::Mask,
            "BLEND" => AlphaMode::Blend,
            _ => AlphaMode::Opaque,
        })
    }
}
