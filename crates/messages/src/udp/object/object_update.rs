use crate::{
    errors::ParseError,
    http::scene::SculptType,
    packet::{
        header::{Header, PacketFrequency},
        packet_protocol::{Packet, PacketData},
        packet_types::PacketType,
    },
    parse,
    udp::object::util::ObjectUpdateData,
    utils::{
        material::MaterialType, object_types::ObjectType, path::PrimPath, prim_flags::PrimFlags,
        sound::AttachedSound, texture_entry::TextureEntries,
    },
};
use base64::Engine;
use benthic_protocol::{avatar::types::AttachPoint, objects::types::TextureAnimation};
use byteorder::{LittleEndian, ReadBytesExt};
use glam::{Quat, Vec3, Vec4};
use rgb::Rgba;
use serde::{Deserialize, Serialize};
use serde_llsd_benthic::LLSDValue;
use std::io::{Cursor, Read};
use uuid::Uuid;

impl Packet {
    /// create a new object update packet
    pub fn new_object_update(object_update: ObjectUpdate) -> Self {
        Packet {
            header: Header {
                id: 12,
                reliable: true,
                zerocoded: true,
                frequency: PacketFrequency::High,
                ..Default::default()
            },
            body: PacketType::ObjectUpdate(Box::new(object_update)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
/// The object update packet. Receives object information. Is the first packet received when
/// spawning objects into the viewer.
pub struct ObjectUpdate {
    /// region handle
    pub region_handle: u64,
    /// The current lag from the server. Used by physics simulations to keep up with real time.
    pub time_dilation: f32,
    /// The region local ID of the tasks. Used for most operations in lieu of the task's full UUID
    pub id: u32,
    /// Used to determine species of grass, and overloaded by avatar object updates to determine attachment point.
    pub state: u8,
    /// Full UUID of the object
    pub full_id: Uuid,
    /// Crc used for cache invalidation
    pub crc: u32,
    /// Type of object reperesented by the task. Includes avatars, grass, trees, etc
    pub pcode: ObjectType,
    /// Type of material the object is made of.
    pub material: MaterialType,
    /// default action to take when the object is clicked on. Sit, touch, open etc.
    pub click_action: u8,
    /// The size of the object
    pub scale: Vec3,
    /// Values involving rotation, velocity and position.  
    pub motion_data: MotionData,
    /// The local ID of any object this oobject is a child of. Used for creation of object and
    /// attachments. 0 if not present.  
    pub parent_id: Option<u32>,
    /// various pieces of information about object. Stores things like empty inventory, scripted,
    pub update_flags: Option<Vec<PrimFlags>>,
    /// Strores path information for generating primitive geometry
    pub primitive_geometry: PrimPath,
    /// Full property list for each object's face, including textures and colors.
    pub texture_entry: Option<TextureEntries>,
    /// Properties for texture animation
    pub texture_animation: Option<TextureAnimation>,
    /// Name values associate with the object, such as avatar name.
    /// Also can be used to store certain types of attachment data.
    pub name_value: Option<String>,
    /// Generic appended data
    pub data: Vec<u8>,
    /// Text that hovers over the object
    pub text: String,
    /// Color of the text that hovers over the object
    pub text_color: Rgba<u8>,
    /// URL for the media attached to the object. Always a webpage.
    pub media_url: String,
    /// Attached particle system details
    pub particle_system_block: Vec<u8>,
    /// Data related to flexible primitives, sculpt data, or attached light data.
    pub extra_params: Option<Vec<ExtraParams>>,
    /// Sound attached to the object
    pub sound: AttachedSound,
    /// Type of joint associated with the object. Should be unused
    pub joint_type: u8,
    /// Pivot of joint associated with the object. Should be unused.
    pub joint_pivot: Vec3,
    /// Offset or axies used by certain joint types. Should be unused.
    pub joint_axis_or_anchor: Vec3,
}

impl ObjectUpdateData for ObjectUpdate {
    fn object_type(&self) -> ObjectType {
        self.pcode
    }
    fn full_id(&self) -> Uuid {
        self.full_id
    }
    fn parent_id(&self) -> Option<u32> {
        self.parent_id
    }
    fn local_id(&self) -> u32 {
        self.id
    }
    fn name_value(&self) -> Option<String> {
        self.name_value.clone()
    }
    fn position(&self) -> Vec3 {
        self.motion_data.position
    }
    fn rotation(&self) -> Quat {
        self.motion_data.rotation
    }
    fn scale(&self) -> Vec3 {
        self.scale
    }
    fn texture(&self) -> &Option<TextureEntries> {
        &self.texture_entry
    }
    fn crc(&self) -> u32 {
        self.crc
    }
    fn extra_params(&self) -> Option<Vec<ExtraParams>> {
        self.extra_params.clone()
    }
    fn sculpt_path(&self) -> Option<PrimPath> {
        Some(self.primitive_geometry.clone())
    }
    fn texture_animation(&self) -> Option<TextureAnimation> {
        self.texture_animation.clone()
    }
    fn pbr_materials(&self) -> Option<MaterialsData> {
        self.extra_params
            .as_ref()?
            .iter()
            .find_map(|param| match param {
                ExtraParams::Materials(data) => Some(data.clone()),
                _ => None,
            })
    }
    fn attachment_state(&self) -> AttachPoint {
        AttachPoint::from_u8(self.state)
    }
}

impl PacketData for ObjectUpdate {
    fn from_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        let mut cursor = Cursor::new(bytes);

        // read the regionhandle as two u32s instead of one u64
        let region_handle = parse!(cursor.read_u64::<LittleEndian>())?;
        let time_dilation = parse!(cursor.read_u16::<LittleEndian>())? as f32 / 65535.0;

        // unsure what this is, but this sets the correct packet alignment
        let _offset = parse!(cursor.read_u8())?;
        let id = parse!(cursor.read_u32::<LittleEndian>())?;
        let state = parse!(cursor.read_u8())?;

        let mut full_id_bytes = [0u8; 16];
        parse!(cursor.read_exact(&mut full_id_bytes))?;
        let full_id = Uuid::from_bytes(full_id_bytes);

        let crc = parse!(cursor.read_u32::<LittleEndian>())?;

        let pcode = ObjectType::from_bytes(&parse!(cursor.read_u8())?);
        let material = MaterialType::from_bytes(&parse!(cursor.read_u8())?);
        let click_action = parse!(cursor.read_u8())?;

        let scale_x = parse!(cursor.read_f32::<LittleEndian>())?;
        let scale_y = parse!(cursor.read_f32::<LittleEndian>())?;
        let scale_z = parse!(cursor.read_f32::<LittleEndian>())?;
        let scale = Vec3 {
            x: scale_x,
            y: scale_y,
            z: scale_z,
        };

        // for Patch objects, this is always 60.
        let motion_data_length = parse!(cursor.read_u8())?;
        let mut motion_data = vec![0u8; motion_data_length as usize];
        parse!(cursor.read_exact(&mut motion_data))?;
        let motion_data = MotionData::from_bytes(&motion_data)?;

        let parent_id = parse!(cursor.read_u32::<LittleEndian>())?;
        let parent_id = (parent_id != 0).then_some(parent_id);
        let update_flags = PrimFlags::from_bits_object(parse!(cursor.read_u32::<LittleEndian>())?);

        // this section is always 23 bytes
        let mut geometry_bytes = [0u8; 23];
        parse!(cursor.read_exact(&mut geometry_bytes))?;
        let primitive_geometry = parse!(PrimPath::from_bytes(&geometry_bytes))?;

        let texture_entry_length = parse!(cursor.read_u16::<LittleEndian>())?;
        let mut texture_entry_bytes = vec![0u8; texture_entry_length as usize];
        parse!(cursor.read_exact(&mut texture_entry_bytes))?;
        let texture_entry = Some(TextureEntries::from_bytes(&texture_entry_bytes)?);

        let texture_animation_length = parse!(cursor.read_u8())?;
        let texture_animation = if texture_animation_length == 16 {
            let mut bytes = [0u8; 16];
            parse!(cursor.read_exact(&mut bytes))?;
            TextureAnimation::from_bytes(&bytes)
        } else {
            let mut bytes = vec![0u8; texture_animation_length as usize];
            parse!(cursor.read_exact(&mut bytes))?;
            None
        };

        let name_value_length = parse!(cursor.read_u16::<LittleEndian>())?;
        let mut name_value = vec![0u8; name_value_length as usize];
        parse!(cursor.read_exact(&mut name_value))?;
        let name_value = String::from_utf8_lossy(&name_value).to_string();
        let name_value = if name_value.is_empty() {
            None
        } else {
            Some(name_value)
        };

        let data_length = parse!(cursor.read_u16::<LittleEndian>())?;
        let mut data = vec![0u8; data_length as usize];
        parse!(cursor.read_exact(&mut data))?;

        let text_length = parse!(cursor.read_u8())?;
        let mut text = vec![0u8; text_length as usize];
        parse!(cursor.read_exact(&mut text))?;
        let text = String::from_utf8_lossy(&text).to_string();

        // TextColor is Fixed 4
        let r = parse!(cursor.read_u8())?;
        let g = parse!(cursor.read_u8())?;
        let b = parse!(cursor.read_u8())?;
        let a = parse!(cursor.read_u8())?;
        let text_color = Rgba {
            r,
            g,
            b,
            a: 255 - a,
        }; // alpha is inverted on the wire. why.

        let media_url_length = parse!(cursor.read_u8())?;
        let mut media_url = vec![0u8; media_url_length as usize];
        parse!(cursor.read_exact(&mut media_url))?;
        let media_url = String::from_utf8_lossy(&media_url).to_string();

        let particle_system_block_length = parse!(cursor.read_u8())?;
        let mut particle_system_block = vec![0u8; particle_system_block_length as usize];
        parse!(cursor.read_exact(&mut particle_system_block))?;

        let extra_params_length = parse!(cursor.read_u8())?;
        let extra_params = if extra_params_length > 0 {
            let mut extra_params_bytes = vec![0u8; extra_params_length as usize];
            parse!(cursor.read_exact(&mut extra_params_bytes))?;

            let (extra_params, _read_count) = parse!(ExtraParams::from_bytes(&extra_params_bytes))?;

            Some(extra_params)
        } else {
            None
        };

        let mut sound_bytes = [0u8; 41];
        parse!(cursor.read_exact(&mut sound_bytes))?;
        let sound = parse!(AttachedSound::from_bytes(&sound_bytes))?;

        let joint_type = parse!(cursor.read_u8())?;

        let joint_pivot_x = parse!(cursor.read_f32::<LittleEndian>())?;
        let joint_pivot_y = parse!(cursor.read_f32::<LittleEndian>())?;
        let joint_pivot_z = parse!(cursor.read_f32::<LittleEndian>())?;

        let joint_pivot = Vec3 {
            x: joint_pivot_x,
            y: joint_pivot_y,
            z: joint_pivot_z,
        };

        let joint_axis_or_anchor_x = parse!(cursor.read_f32::<LittleEndian>())?;
        let joint_axis_or_anchor_y = parse!(cursor.read_f32::<LittleEndian>())?;
        let joint_axis_or_anchor_z = parse!(cursor.read_f32::<LittleEndian>())?;

        let joint_axis_or_anchor = Vec3 {
            x: joint_axis_or_anchor_x,
            y: joint_axis_or_anchor_y,
            z: joint_axis_or_anchor_z,
        };

        let update = ObjectUpdate {
            region_handle,
            time_dilation,
            id,
            state,
            full_id,
            crc,
            pcode,
            click_action,
            scale,
            material,
            motion_data,
            parent_id,
            update_flags,
            primitive_geometry,
            texture_entry,
            texture_animation,
            name_value,
            data,
            text,
            text_color,
            media_url,
            particle_system_block,
            extra_params,
            sound,
            joint_type,
            joint_pivot,
            joint_axis_or_anchor,
        };

        Ok(update)
    }

    fn to_bytes(&self) -> Vec<u8> {
        Vec::new()
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
/// Stores ObjectUpdate update fields
/// This contains information about the position, velocity, acceleration and etc of the object.
/// Stores all values as f32s, despite them coming in as variable length values.
pub struct MotionData {
    /// The collision plane for setting the user's foot angle
    pub foot_collision_plane: Option<Vec4>,
    /// The location of the object in the world  
    pub position: Vec3,
    /// The speed at which the object is moving
    pub velocity: Vec3,
    /// How fast the object is accelerating
    pub acceleration: Vec3,
    /// The roatation of the object
    pub rotation: Quat,
    /// The angular velocity of the object
    pub angular_velocity: Vec3,
}
impl MotionData {
    /// Converts a vector of bytes to a MotionData object
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        match bytes.len() {
            76 => Self::from_bytes_foot_collision_high(bytes),
            60 => Self::from_bytes_high(bytes),
            48 => Self::from_bytes_foot_collision_medium(bytes),
            32 => Self::from_bytes_medium(bytes),
            16 => Self::from_bytes_low(bytes),
            _ => Err(ParseError::message("Incorrect MotionData size")),
        }
    }

    fn from_bytes_foot_collision_high(bytes: &[u8]) -> Result<Self, ParseError> {
        let mut cursor = Cursor::new(bytes);

        let collision_plane = Vec4::new(
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
        );

        let mut update_bytes = [0u8; 60];
        parse!(cursor.read_exact(&mut update_bytes))?;

        let mut update = Self::from_bytes_high(&update_bytes)?;
        update.foot_collision_plane = Some(collision_plane);

        Ok(update)
    }

    fn from_bytes_foot_collision_medium(bytes: &[u8]) -> Result<Self, ParseError> {
        let mut cursor = Cursor::new(bytes);

        let collision_plane = Vec4::new(
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
        );

        let mut update_bytes = [0u8; 32];
        parse!(cursor.read_exact(&mut update_bytes))?;

        let mut update = Self::from_bytes_medium(&update_bytes)?;
        update.foot_collision_plane = Some(collision_plane);

        Ok(update)
    }

    fn from_bytes_high(bytes: &[u8]) -> Result<Self, ParseError> {
        let mut cursor = Cursor::new(bytes);

        let position = Vec3::new(
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
        );

        let velocity = Vec3::new(
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
        );

        let acceleration = Vec3::new(
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
        );

        let x = parse!(cursor.read_f32::<LittleEndian>())?;
        let y = parse!(cursor.read_f32::<LittleEndian>())?;
        let z = parse!(cursor.read_f32::<LittleEndian>())?;

        let w_sq = 1.0 - x * x - y * y - z * z;
        let w = if w_sq > 0.0 { w_sq.sqrt() } else { 0.0 };
        let rotation = Quat::from_xyzw(x, y, z, w);

        let angular_velocity = Vec3::new(
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
            parse!(cursor.read_f32::<LittleEndian>())?,
        );

        Ok(Self {
            foot_collision_plane: None,
            position,
            velocity,
            acceleration,
            rotation,
            angular_velocity,
        })
    }

    fn from_bytes_medium(bytes: &[u8]) -> Result<Self, ParseError> {
        let mut cursor = Cursor::new(bytes);

        let position = Vec3::new(
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
        );

        let velocity = Vec3::new(
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
        );

        let acceleration = Vec3::new(
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
        );

        let x = parse!(cursor.read_u16::<LittleEndian>())? as f32;
        let y = parse!(cursor.read_u16::<LittleEndian>())? as f32;
        let z = parse!(cursor.read_u16::<LittleEndian>())? as f32;

        let w_sq = 1.0 - x * x - y * y - z * z;
        let w = if w_sq > 0.0 { w_sq.sqrt() } else { 0.0 };
        let rotation = Quat::from_xyzw(x, y, z, w);

        let angular_velocity = Vec3::new(
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
            parse!(cursor.read_u16::<LittleEndian>())? as f32,
        );

        Ok(Self {
            foot_collision_plane: None,
            position,
            velocity,
            acceleration,
            rotation,
            angular_velocity,
        })
    }

    fn from_bytes_low(bytes: &[u8]) -> Result<Self, ParseError> {
        let mut cursor = Cursor::new(bytes);

        let position = Vec3::new(
            parse!(cursor.read_u8())? as f32,
            parse!(cursor.read_u8())? as f32,
            parse!(cursor.read_u8())? as f32,
        );

        let velocity = Vec3::new(
            parse!(cursor.read_u8())? as f32,
            parse!(cursor.read_u8())? as f32,
            parse!(cursor.read_u8())? as f32,
        );

        let acceleration = Vec3::new(
            parse!(cursor.read_u8())? as f32,
            parse!(cursor.read_u8())? as f32,
            parse!(cursor.read_u8())? as f32,
        );

        let x = parse!(cursor.read_u8())? as f32;
        let y = parse!(cursor.read_u8())? as f32;
        let z = parse!(cursor.read_u8())? as f32;

        let w_sq = 1.0 - x * x - y * y - z * z;
        let w = if w_sq > 0.0 { w_sq.sqrt() } else { 0.0 };
        let rotation = Quat::from_xyzw(x, y, z, w);

        let angular_velocity = Vec3::new(
            parse!(cursor.read_u8())? as f32,
            parse!(cursor.read_u8())? as f32,
            parse!(cursor.read_u8())? as f32,
        );

        Ok(Self {
            foot_collision_plane: None,
            position,
            velocity,
            acceleration,
            rotation,
            angular_velocity,
        })
    }
}
/// Type enum for extra parmeters included in object updates, used for decoding from a byte to a
/// usable enum
#[derive(Debug)]
pub enum ParamTypeTag {
    /// data for flexible params
    Flexi,
    /// data for light params
    Light,
    /// data for sculpt params, includes mesh data
    Sculpt,
    /// data for projection params
    Projection,
    /// data for mesh flag params
    MeshFlags,
    /// data for materials
    Materials,
    /// data for reflection probes
    ReflectionProbe,
    /// unknown data
    Unknown,
}

impl ParamTypeTag {
    /// convert from u8 byte to a parameter enum
    pub fn from_bytes(byte: &u16) -> Self {
        match byte {
            16 => ParamTypeTag::Flexi,
            32 => ParamTypeTag::Light,
            48 => ParamTypeTag::Sculpt,
            64 => ParamTypeTag::Projection,
            112 => ParamTypeTag::MeshFlags,
            128 => ParamTypeTag::Materials,
            144 => ParamTypeTag::ReflectionProbe,
            _ => ParamTypeTag::Unknown,
        }
    }
}

/// Extra parameter enum to allow the object update to contain multiple params
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExtraParams {
    /// flexi data
    Flexi(FlexiData),
    /// light data
    Light(LightData),
    /// sculpt data, includes mesh data
    Sculpt(SculptData),
    /// projection data
    Projection(ProjectionData),
    /// mesh flags
    MeshFlags(MeshFlagsData),
    /// material data
    Materials(MaterialsData),
    /// reflection probe data
    ReflectionProbe(ReflectionProbeData),
    /// unknown
    Unknown(UnknownData),
}

/// Sculpt data. Includes the mesh data
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SculptData {
    /// the ID of the sculpt texture. This is used as the asset ID for retrieving full mesh data
    /// from the ViewerAsset capability endpoint
    pub texture_id: Uuid,
    /// the type of the sculpt. If the sculpt type is 5, the packet contains a mesh.
    pub sculpt_type: SculptType,
    /// Whether the sculpt geometry is inverted (bit 6).
    pub invert: bool,
    /// Whether the sculpt geometry is mirrored (bit 7).
    pub mirror: bool,
}
impl SculptData {
    /// converts bytes to a SculptData object
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        let mut cursor = Cursor::new(bytes);

        let mut texture_id_bytes = [0u8; 16];
        parse!(cursor.read_exact(&mut texture_id_bytes))?;
        let texture_id = Uuid::from_bytes(texture_id_bytes);

        let raw = parse!(cursor.read_u8())?;

        Ok(SculptData {
            texture_id,
            sculpt_type: SculptType::from_bytes(&(raw & 0x07)),
            invert: raw & 0x40 != 0,
            mirror: raw & 0x80 != 0,
        })
    }
}

/// This contains the GLTF override per-face material data.
/// This UUID is used to retrieve PBR material data from an endpoint.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MaterialsData {
    /// (texture entry faceID , asset_id) pairs  
    pub faces: Vec<(u8, Uuid)>,
}

impl MaterialsData {
    /// Parse material data from incoming bytes
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        let mut cursor = Cursor::new(bytes);
        let count = parse!(cursor.read_u8())?;
        let mut faces = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let te_idx = parse!(cursor.read_u8())?;
            let mut id_bytes = [0u8; 16];
            parse!(cursor.read_exact(&mut id_bytes))?;
            faces.push((te_idx, Uuid::from_bytes(id_bytes)));
        }
        Ok(MaterialsData { faces })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
///TODO: UNIMPLEMENTED
pub struct FlexiData {
    ///TODO: UNIMPLEMENTED
    pub bytes: Vec<u8>,
}
impl FlexiData {
    ///TODO: UNIMPLEMENTED
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        Ok(FlexiData {
            bytes: bytes.to_vec(),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
///TODO: UNIMPLEMENTED
pub struct LightData {
    ///TODO: UNIMPLEMENTED
    pub bytes: Vec<u8>,
}
impl LightData {
    ///TODO: UNIMPLEMENTED
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        Ok(LightData {
            bytes: bytes.to_vec(),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
///TODO: UNIMPLEMENTED
pub struct ProjectionData {
    ///TODO: UNIMPLEMENTED
    pub bytes: Vec<u8>,
}
impl ProjectionData {
    ///TODO: UNIMPLEMENTED
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        Ok(ProjectionData {
            bytes: bytes.to_vec(),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
///TODO: UNIMPLEMENTED
pub struct MeshFlagsData {
    ///TODO: UNIMPLEMENTED
    pub bytes: Vec<u8>,
}
impl MeshFlagsData {
    ///TODO: UNIMPLEMENTED
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        Ok(MeshFlagsData {
            bytes: bytes.to_vec(),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
///TODO: UNIMPLEMENTED
pub struct ReflectionProbeData {
    ///TODO: UNIMPLEMENTED
    pub bytes: Vec<u8>,
}
impl ReflectionProbeData {
    ///TODO: UNIMPLEMENTED
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        Ok(ReflectionProbeData {
            bytes: bytes.to_vec(),
        })
    }
}

/// If the type is unknown, store the extra params directly as bytes
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UnknownData {
    /// the unknown bytes
    pub bytes: Vec<u8>,
}
impl UnknownData {
    /// directly store the bytes
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        Ok(UnknownData {
            bytes: bytes.to_vec(),
        })
    }
}
impl Default for ExtraParams {
    fn default() -> Self {
        ExtraParams::Unknown(UnknownData { bytes: Vec::new() })
    }
}

impl ExtraParams {
    /// Parse an object update from bytes
    /// This has to return a usize, because of the weird way compressed object
    /// update packets store their extra_params field.
    pub fn from_bytes(bytes: &[u8]) -> Result<(Vec<Self>, u64), ParseError> {
        let mut cursor = Cursor::new(bytes);
        let start = cursor.position();
        let extra_params_count = parse!(cursor.read_u8())?;
        let mut extra_params = Vec::new();

        for _ in 0..extra_params_count {
            let param_type = parse!(cursor.read_u16::<LittleEndian>())?;
            let param_type_tag = ParamTypeTag::from_bytes(&param_type);
            let param_length = parse!(cursor.read_u32::<LittleEndian>())?;
            let mut param_data = vec![0u8; param_length as usize];
            parse!(cursor.read_exact(&mut param_data))?;

            let param = match param_type_tag {
                ParamTypeTag::Flexi => ExtraParams::Flexi(FlexiData::from_bytes(&param_data)?),
                ParamTypeTag::Light => ExtraParams::Light(LightData::from_bytes(&param_data)?),
                ParamTypeTag::Sculpt => ExtraParams::Sculpt(SculptData::from_bytes(&param_data)?),
                ParamTypeTag::Projection => {
                    ExtraParams::Projection(ProjectionData::from_bytes(&param_data)?)
                }
                ParamTypeTag::MeshFlags => {
                    ExtraParams::MeshFlags(MeshFlagsData::from_bytes(&param_data)?)
                }
                ParamTypeTag::Materials => {
                    ExtraParams::Materials(MaterialsData::from_bytes(&param_data)?)
                }
                ParamTypeTag::ReflectionProbe => {
                    ExtraParams::ReflectionProbe(ReflectionProbeData::from_bytes(&param_data)?)
                }
                ParamTypeTag::Unknown => {
                    ExtraParams::Unknown(UnknownData::from_bytes(&param_data)?)
                }
            };

            extra_params.push(param);
        }

        Ok((extra_params, cursor.position() - start))
    }

    /// Parses an ObjectUpdate from LLSD
    pub fn from_llsd(val: &LLSDValue) -> Result<Vec<Self>, ParseError> {
        let bytes = match val {
            LLSDValue::Binary(b) => b.clone(),

            LLSDValue::String(s) => {
                let s = s.trim();

                if let Some(hex) = s.strip_prefix("b16") {
                    parse!(hex::decode(hex.trim_matches('"')))?
                } else if let Some(b64) = s.strip_prefix("b64") {
                    parse!(base64::engine::general_purpose::STANDARD.decode(b64.trim_matches('"')))?
                } else if s.starts_with("b(") {
                    let start = s
                        .find('"')
                        .ok_or_else(|| ParseError::message("Malformed b(len) binary"))?
                        + 1;

                    let end = s.rfind('"').unwrap_or(s.len());
                    s[start..end].as_bytes().to_vec()
                } else {
                    parse!(base64::engine::general_purpose::STANDARD.decode(s))?
                }
            }

            _ => return Err(ParseError::message("ExtraParams is not binary")),
        };

        let (extra_params, _) = Self::from_bytes(&bytes)?;
        Ok(extra_params)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// the access levels found in AttachItem data
pub enum Access {
    /// user is unable to modify
    ReadOnly,
    /// user is able to write but not read the contents
    WriteOnly,
    /// user is able to both modify and read
    ReadWrite,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// the scope of the AttachItem data
pub enum Scope {
    /// object is shared globally, and not owned by a user
    Global,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Objects that are attached to other objects contain AttachItem data in the ObjectUpdate name.
pub struct AttachItem {
    /// the ID of the object that can be used to look up this object in the user's inventory
    pub id: Uuid,
    /// the user's access level of the object
    pub access: Access,
    /// the object's scope
    pub scope: Scope,
}

impl AttachItem {
    /// Primitive objects rezzed from inventory have their metadata stored in a reference to the
    /// object in the user or the global inventory. This is stored in a string that needs to be
    /// parsed.
    pub fn parse_attach_item(data: &String) -> Result<Self, ParseError> {
        let parts: Vec<&str> = data.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(ParseError::message(format!(
                "AttachItem has incorrect length: {:?}",
                data,
            )));
        }
        let id_str = parts[4].trim_end_matches('\0');
        let id = parse!(Uuid::parse_str(id_str))?;
        let access = match parts[2] {
            "RW" => Access::ReadWrite,
            "R" => Access::ReadOnly,
            "W" => Access::WriteOnly,
            _ => {
                return Err(ParseError::message(format!(
                    "AttachItem has incorrect access value: {:?}, {:?}",
                    parts[3], data
                )));
            }
        };

        let scope = match parts[3] {
            "SV" => Scope::Global,
            _ => {
                return Err(ParseError::message(format!(
                    "AttachItem has incorrect scope value: {:?}, {:?}",
                    parts[2], data
                )));
            }
        };
        Ok(AttachItem { id, scope, access })
    }
}
