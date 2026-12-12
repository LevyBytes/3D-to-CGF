//! Names for the chunk kinds and vertex stream tags, which the files store as 32-bit numbers.

pub mod chunk {
    pub const EXPORT_FLAGS: u32 = 0xBE5E_493E;
    pub const MATERIAL_NAME: u32 = 0x8335_3333;
    pub const MESH_INFO: u32 = 0x9291_4444;
    pub const GEOMETRY: u32 = 0xB875_7777;
    pub const NODE_MESH_COMBOS: u32 = 0x7069_7FDA;
    pub const LOD_DISTANCE: u32 = 0x9351_756F;
    pub const STATIC_PHYSICS: u32 = 0x58DE_1772;
    pub const COMPILED_BONES: u32 = 0xC201_1111;
    pub const COMPILED_BONES_V901: u32 = 0xC201_973C;
    pub const PHYSICAL_HIERARCHY: u32 = 0x90C6_2222;
    pub const CLIP_DATA: u32 = 0x194F_BC50;
    /// The one clip of a single-clip file, and the facts about it.
    pub const SINGLE_CLIP: u32 = 0xA949_6CB5;
    pub const SINGLE_CLIP_INFO: u32 = 0x4733_C6ED;
    pub const CLIP_INDEX: u32 = 0xF735_1608;
    pub const BLEND_SHAPES: u32 = 0xF5C6_EB5B;
    pub const BLEND_SHAPES_GPU: u32 = 0x57A3_8888;
    pub const PROTOS_INFO: u32 = 0xF708_6666;
    pub const RIG_INFO: u32 = 0x7E03_5555;
    pub const RIG_LOGIC: u32 = 0x0A24_85B6;
    pub const SKELETON: u32 = 0x1BBC_4103;
    pub const VIS_AREAS: u32 = 0xB324_59D2;
    pub const POSITION_BONE_MAP: u32 = 0x2B7E_CF9F;
    pub const DRAW_LIST: u32 = 0xE018_1074;

    pub fn name(kind: u32) -> &'static str {
        match kind {
            EXPORT_FLAGS => "ExportFlags",
            MATERIAL_NAME => "MaterialName",
            MESH_INFO => "MeshInfo",
            GEOMETRY => "Geometry",
            NODE_MESH_COMBOS => "NodeMeshCombos",
            LOD_DISTANCE => "LodDistance",
            STATIC_PHYSICS => "StaticPhysics",
            COMPILED_BONES => "CompiledBones",
            COMPILED_BONES_V901 => "CompiledBonesV901",
            PHYSICAL_HIERARCHY => "PhysicalHierarchy",
            CLIP_DATA => "ClipData",
            CLIP_INDEX => "ClipIndex",
            SINGLE_CLIP => "SingleClip",
            SINGLE_CLIP_INFO => "SingleClipInfo",
            BLEND_SHAPES => "BlendShapes",
            BLEND_SHAPES_GPU => "BlendShapesGpu",
            PROTOS_INFO => "ProtosInfo",
            RIG_INFO => "RigInfo",
            RIG_LOGIC => "RigLogic",
            SKELETON => "Skeleton",
            VIS_AREAS => "VisAreas",
            POSITION_BONE_MAP => "PositionBoneMap",
            DRAW_LIST => "DrawList",
            _ => "unknown",
        }
    }
}

pub mod stream {
    pub const INDICES: u32 = 0xEECD_C168;
    pub const VERTS_UVS: u32 = 0x9132_9AE9;
    pub const VERTS_UVS_2: u32 = 0xB3A7_0D5E;
    pub const NORMALS: u32 = 0x9CF3_F615;
    pub const NORMALS_2: u32 = 0x38A5_81FE;
    pub const TANGENTS: u32 = 0xB95E_9A1B;
    pub const QTANGENTS: u32 = 0xEE05_7252;
    pub const BONE_MAP: u32 = 0x677C_7B23;
    pub const BONE_MAP_32: u32 = 0x6ECA_3708;
    pub const COLORS_2: u32 = 0xD9EE_D421;
    pub const UNKNOWN_9D51: u32 = 0x9D51_C5EE;

    pub fn name(tag: u32) -> &'static str {
        match tag {
            INDICES => "Indices",
            VERTS_UVS => "VertsUvs",
            VERTS_UVS_2 => "VertsUvs2",
            NORMALS => "Normals",
            NORMALS_2 => "Normals2",
            TANGENTS => "Tangents",
            QTANGENTS => "QTangents",
            BONE_MAP => "BoneMap",
            BONE_MAP_32 => "BoneMap32",
            COLORS_2 => "Colors2",
            UNKNOWN_9D51 => "Unknown9D51",
            _ => "unknown",
        }
    }
}
