//! Building new mesh chunks from a decoded or converted mesh.
//!
//! Every rule here was read off shipped files and is checked against them by the round trip:
//! a shipped mesh, decoded and built again, has to come back the same.

use crate::bytes::{Error, Result, Writer};
use crate::container::{Chunk, Container};
use crate::encode;
use crate::geometry::{Geometry, Stream, SubMesh};
use crate::material::{MaterialName, MeshInfo, Slot};
use crate::mesh::{Mesh, Part};
use crate::names::chunk as names;
use crate::names::stream;
use crate::nodes::{ExportFlags, LodDistance, Node, NodeTree};
use crate::xmlb::Element;

/// The most vertices one page of 16-bit indices can reach.
const PAGE: u32 = 65536;

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len = dot(v, v).sqrt();
    if len > 1e-12 && len.is_finite() { [v[0] / len, v[1] / len, v[2] / len] } else { fallback }
}

/// Lay a mesh out the way the files want it: one part per material and node, in material
/// order, each part's vertices in one unbroken run, and a full frame on every vertex.
///
/// A vertex used by two parts is copied. Missing normals come from the triangles; missing
/// tangents come from the UVs.
pub fn prepare(mesh: &Mesh) -> Result<Mesh> {
    let count = mesh.positions.len();
    for part in &mesh.parts {
        if part.indices.len() % 3 != 0 {
            return Err(Error::new(0, "a part's index count is not a multiple of 3"));
        }
        if part.indices.iter().any(|&i| i as usize >= count) {
            return Err(Error::new(0, "an index passes the vertices"));
        }
    }
    let mut keys: Vec<(u16, u16)> = mesh.parts.iter().map(|p| (p.material, p.node)).collect();
    keys.sort_unstable();
    keys.dedup();

    let mut out = Mesh::default();
    let has = |len: usize| len == count && count > 0;
    let (uvs, colors, skinned) = (has(mesh.uvs.len()), has(mesh.colors.len()), has(mesh.joints.len()) && has(mesh.weights.len()));
    let frames = has(mesh.normals.len()) && has(mesh.tangents.len()) && has(mesh.bitangents.len());
    let normals = has(mesh.normals.len());
    for (material, node) in keys {
        let mut used: Vec<u32> = mesh
            .parts
            .iter()
            .filter(|p| p.material == material && p.node == node)
            .flat_map(|p| p.indices.iter().copied())
            .collect();
        used.sort_unstable();
        used.dedup();
        let first = out.positions.len() as u32;
        for &i in &used {
            let i = i as usize;
            out.positions.push(mesh.positions[i]);
            out.uvs.push(if uvs { mesh.uvs[i] } else { [0.0; 2] });
            out.colors.push(if colors { mesh.colors[i] } else { [255, 255, 255, material_alpha(material)] });
            if normals {
                out.normals.push(mesh.normals[i]);
            }
            if frames {
                out.tangents.push(mesh.tangents[i]);
                out.bitangents.push(mesh.bitangents[i]);
            }
            if skinned {
                out.joints.push(mesh.joints[i]);
                out.weights.push(mesh.weights[i]);
            }
        }
        let indices = mesh
            .parts
            .iter()
            .filter(|p| p.material == material && p.node == node)
            .flat_map(|p| p.indices.iter())
            .map(|i| first + used.binary_search(i).expect("every index was collected") as u32)
            .collect();
        out.parts.push(Part { material, node, indices });
    }
    if !normals {
        out.normals = face_normals(&out);
    }
    if !frames {
        let (tangents, bitangents) = frames_from_uvs(&out);
        out.tangents = tangents;
        out.bitangents = bitangents;
    }
    Ok(out)
}

/// The vertex alpha stored meshes give a part: 255 less its sub-material number. Layered
/// materials read it to tell their sub-materials apart; with 255 everywhere every
/// sub-material after the first draws flat black. Measured on 1,314 stored meshes: 5,608
/// parts carry it, the rest (eyes, teeth, horns, saliva) carry 255 on shaders that do not
/// read it.
pub fn material_alpha(material: u16) -> u8 {
    255u16.saturating_sub(material) as u8
}

/// Give every vertex of a laid-out mesh (see `prepare`, which gives each part vertices of
/// its own) the alpha of its part's sub-material, keeping its colour. Returns how many
/// vertices had an alpha of their own other than 255 that was replaced.
pub fn alpha_from_material(mesh: &mut Mesh) -> usize {
    if mesh.colors.len() != mesh.positions.len() {
        mesh.colors = vec![[255; 4]; mesh.positions.len()];
    }
    let mut replaced = 0;
    for part in &mesh.parts {
        let alpha = material_alpha(part.material);
        for &i in &part.indices {
            let c = &mut mesh.colors[i as usize];
            if c[3] != 255 && c[3] != alpha {
                replaced += 1;
            }
            c[3] = alpha;
        }
    }
    replaced
}

/// Area-weighted vertex normals.
fn face_normals(mesh: &Mesh) -> Vec<[f32; 3]> {
    let mut sums = vec![[0.0f32; 3]; mesh.positions.len()];
    for part in &mesh.parts {
        for tri in part.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            let n = cross(sub(mesh.positions[b], mesh.positions[a]), sub(mesh.positions[c], mesh.positions[a]));
            for i in [a, b, c] {
                for k in 0..3 {
                    sums[i][k] += n[k];
                }
            }
        }
    }
    sums.into_iter().map(|n| unit(n, [0.0, 0.0, 1.0])).collect()
}

/// Tangents along the U direction of the UVs, squared up against the normals, and the
/// bitangents that complete each frame.
pub(crate) fn frames_from_uvs(mesh: &Mesh) -> (Vec<[f32; 4]>, Vec<[f32; 3]>) {
    let count = mesh.positions.len();
    let mut tan = vec![[0.0f32; 3]; count];
    let mut bit = vec![[0.0f32; 3]; count];
    for part in &mesh.parts {
        for tri in part.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            let (e1, e2) = (sub(mesh.positions[b], mesh.positions[a]), sub(mesh.positions[c], mesh.positions[a]));
            let (u1, v1) = (mesh.uvs[b][0] - mesh.uvs[a][0], mesh.uvs[b][1] - mesh.uvs[a][1]);
            let (u2, v2) = (mesh.uvs[c][0] - mesh.uvs[a][0], mesh.uvs[c][1] - mesh.uvs[a][1]);
            let det = u1 * v2 - u2 * v1;
            if det.abs() < 1e-20 {
                continue;
            }
            for i in [a, b, c] {
                for k in 0..3 {
                    tan[i][k] += (e1[k] * v2 - e2[k] * v1) / det;
                    bit[i][k] += (e2[k] * u1 - e1[k] * u2) / det;
                }
            }
        }
    }
    let mut tangents = Vec::with_capacity(count);
    let mut bitangents = Vec::with_capacity(count);
    for i in 0..count {
        let n = mesh.normals[i];
        // Any direction across the normal will do where the UVs give none.
        let spare = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let raw = if dot(tan[i], tan[i]) > 1e-20 { tan[i] } else { spare };
        let along = dot(raw, n);
        let t = unit([raw[0] - n[0] * along, raw[1] - n[1] * along, raw[2] - n[2] * along], unit(cross(spare, n), [1.0, 0.0, 0.0]));
        // The stored normal is cross(tangent, bitangent) times the side.
        let side = if dot(cross(t, bit[i]), n) < 0.0 { -1.0 } else { 1.0 };
        let b = cross(n, t);
        tangents.push([t[0], t[1], t[2], side]);
        bitangents.push([b[0] * side, b[1] * side, b[2] * side]);
    }
    (tangents, bitangents)
}

/// The surface area and the UV area of one part's triangles.
pub fn areas(mesh: &Mesh, part: &Part) -> (f32, f32) {
    let (mut surface, mut uv) = (0.0f64, 0.0f64);
    for tri in part.indices.chunks_exact(3) {
        let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        let n = cross(sub(mesh.positions[b], mesh.positions[a]), sub(mesh.positions[c], mesh.positions[a]));
        surface += 0.5 * (dot(n, n) as f64).sqrt();
        if mesh.uvs.len() == mesh.positions.len() {
            let (p, q, r) = (mesh.uvs[a], mesh.uvs[b], mesh.uvs[c]);
            uv += 0.5 * (((q[0] - p[0]) * (r[1] - p[1]) - (r[0] - p[0]) * (q[1] - p[1])) as f64).abs();
        }
    }
    (surface as f32, uv as f32)
}

/// What a static mesh's geometry chunk needs beyond the mesh itself.
pub struct StaticSpec<'a> {
    /// A mesh laid out by `prepare`.
    pub mesh: &'a Mesh,
    /// The distance at which this detail level takes over.
    pub lod_distance: f32,
    /// Each part's surface area at full detail, for a lower detail level. `None` at full detail.
    pub full_areas: Option<&'a [f32]>,
}

/// The geometry chunk of a static mesh with one node.
pub fn static_geometry(spec: &StaticSpec) -> Result<Geometry> {
    let mesh = spec.mesh;
    let count = mesh.positions.len();
    let (submeshes, indices) = submesh_table(mesh, spec.full_areas)?;
    let (min, max) = mesh.bounds().expect("the mesh has vertices");
    let index_bytes = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
    let streams = vec![
        Stream { tag: stream::INDICES, element_size: 2, data: index_bytes },
        Stream { tag: stream::VERTS_UVS_2, element_size: 16, data: encode::vertices(mesh, min, max, true) },
        Stream { tag: stream::QTANGENTS, element_size: 8, data: encode::packed_frames(mesh) },
        Stream { tag: stream::UNKNOWN_9D51, element_size: 2, data: vec![0; count * 2] },
    ];
    Ok(Geometry {
        flags: 0,
        flags2: 4,
        vertex_count: count as u32,
        index_count: indices.len() as u32,
        unknown: (spec.lod_distance * spec.lod_distance).to_bits(),
        model_min: min,
        model_max: max,
        scale_min: min,
        scale_max: max,
        vertex_format: 4,
        reserved: [0; 88],
        submeshes,
        extra: Vec::new(),
        streams,
    })
}

/// What a skinned mesh's geometry chunk needs beyond the mesh itself.
pub struct SkinSpec<'a> {
    /// A mesh laid out by `prepare`, with bone numbers and weights on every vertex.
    pub mesh: &'a Mesh,
    /// The chunk's distance word, as the square it stores.
    pub distance_squared: f32,
    /// Each part's surface area at full detail, for a lower detail level. `None` at full detail.
    pub full_areas: Option<&'a [f32]>,
    /// Write the normals as a stream of their own beside the tangent frames.
    pub separate_normals: bool,
}

/// The geometry chunk of a skinned mesh: float positions, a tangent frame quaternion and
/// bone weights per vertex. Four weights per vertex are stored when no vertex has more,
/// eight otherwise. The second word of the chunk counts the streams.
pub fn skin_geometry(spec: &SkinSpec) -> Result<Geometry> {
    let mesh = spec.mesh;
    let count = mesh.positions.len();
    let (submeshes, indices) = submesh_table(mesh, spec.full_areas)?;
    if mesh.joints.len() != count || mesh.weights.len() != count {
        return Err(Error::new(0, "the mesh has no bone weights on every vertex"));
    }
    let (min, max) = mesh.bounds().expect("the mesh has vertices");
    let wide = mesh.weights.iter().any(|w| w[4..].iter().any(|&v| v != 0));
    let index_bytes = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut streams = vec![
        Stream { tag: stream::INDICES, element_size: 2, data: index_bytes },
        Stream { tag: stream::VERTS_UVS, element_size: 20, data: encode::vertices(mesh, min, max, false) },
        Stream { tag: stream::TANGENTS, element_size: 8, data: encode::quaternion_frames(mesh) },
    ];
    if spec.separate_normals {
        streams.push(Stream { tag: stream::NORMALS, element_size: 4, data: encode::packed_normals(mesh) });
    }
    streams.push(if wide {
        Stream { tag: stream::BONE_MAP_32, element_size: 24, data: encode::bone_map(mesh, true) }
    } else {
        Stream { tag: stream::BONE_MAP, element_size: 12, data: encode::bone_map(mesh, false) }
    });
    Ok(Geometry {
        flags: 0,
        flags2: streams.len() as u32,
        vertex_count: count as u32,
        index_count: indices.len() as u32,
        unknown: spec.distance_squared.to_bits(),
        model_min: min,
        model_max: max,
        scale_min: min,
        scale_max: max,
        vertex_format: 2,
        reserved: [0; 88],
        submeshes,
        extra: Vec::new(),
        streams,
    })
}

/// The submesh table and the 16-bit index values of a mesh laid out by `prepare`.
fn submesh_table(mesh: &Mesh, full_areas: Option<&[f32]>) -> Result<(Vec<SubMesh>, Vec<u16>)> {
    let count = mesh.positions.len();
    if count == 0 || mesh.parts.is_empty() {
        return Err(Error::new(0, "the mesh has no vertices or no parts"));
    }
    if mesh.tangents.len() != count || mesh.bitangents.len() != count {
        return Err(Error::new(0, "the mesh was not laid out by prepare"));
    }

    let mut submeshes = Vec::with_capacity(mesh.parts.len());
    let mut indices = Vec::new();
    let (mut next_vertex, mut page_base) = (0u32, 0u32);
    for (i, part) in mesh.parts.iter().enumerate() {
        let lo = part.indices.iter().copied().min().unwrap_or(next_vertex);
        let hi = part.indices.iter().copied().max().unwrap_or(next_vertex);
        if lo != next_vertex && !part.indices.is_empty() {
            return Err(Error::new(0, "the mesh was not laid out by prepare"));
        }
        let vertex_count = if part.indices.is_empty() { 0 } else { hi - lo + 1 };
        // One page of 16-bit indices reaches 65,536 vertices; start a new page when a part
        // would pass the end of the current one.
        if lo + vertex_count - page_base > PAGE {
            page_base = lo;
        }
        if vertex_count > PAGE {
            return Err(Error::new(0, format!("part {i} has {vertex_count} vertices; one part can hold 65,536")));
        }
        let run = &mesh.positions[lo as usize..(lo + vertex_count) as usize];
        let (mut bmin, mut bmax) = (run.first().copied().unwrap_or([0.0; 3]), run.first().copied().unwrap_or([0.0; 3]));
        for p in run {
            for k in 0..3 {
                bmin[k] = bmin[k].min(p[k]);
                bmax[k] = bmax[k].max(p[k]);
            }
        }
        let center = [(bmin[0] + bmax[0]) / 2.0, (bmin[1] + bmax[1]) / 2.0, (bmin[2] + bmax[2]) / 2.0];
        let radius = run.iter().map(|p| dot(sub(*p, center), sub(*p, center)).sqrt()).fold(0.0f32, f32::max);
        let (surface, uv) = areas(mesh, part);
        let density = if surface > 0.0 { uv / surface } else { 0.0 };
        let full = full_areas.and_then(|a| a.get(i).copied()).unwrap_or(surface);
        submeshes.push(SubMesh {
            material: part.material,
            node: part.node,
            first_index: indices.len() as u32,
            index_count: part.indices.len() as u32,
            first_vertex: lo,
            page_base,
            vertex_count,
            radius,
            center,
            unknown0: density.to_bits(),
            unknown1: full.to_bits(),
        });
        indices.extend(part.indices.iter().map(|&v| (v - page_base) as u16));
        next_vertex = lo + vertex_count;
    }
    Ok((submeshes, indices))
}

/// The draw list chunk (kind 0xE0181074) of a static mesh with one node: a header, one record
/// per submesh, a matrix that moves to the model box's centre, and the submesh numbers.
pub fn draw_list(g: &Geometry) -> Vec<u8> {
    let n = g.submeshes.len() as u32;
    let mut w = Writer::new();
    for v in [1, n, 1, 1, n, 1, 0, 0, 0, 0, 0, 0, 0, 0, n] {
        w.u32(v);
    }
    for s in &g.submeshes {
        w.u32(s.first_index);
        w.u32(s.index_count / 3);
        w.u16(0);
        w.u16(0);
        w.u16(0);
        w.u16(s.material);
    }
    for row in 0..3 {
        for col in 0..3 {
            w.f32(if row == col { 1.0 } else { 0.0 });
        }
        w.f32((g.model_min[row] + g.model_max[row]) / 2.0);
    }
    w.u16(0);
    for i in 0..n {
        w.u16(i as u16);
    }
    for _ in 0..n {
        w.u16(0);
    }
    w.u16(1);
    w.align_zero(8);
    w.out
}

/// The mesh info chunk that goes with a geometry chunk.
pub fn mesh_info(g: &Geometry, lod_distance: f32) -> MeshInfo {
    MeshInfo {
        flags: g.flags2,
        vertex_count: g.vertex_count,
        index_count: g.index_count,
        submesh_count: g.submeshes.len() as u32,
        unknown_f: [f32::from_bits(g.unknown), lod_distance],
        min: g.model_min,
        max: g.model_max,
        unknown_u: [48 * g.submeshes.len() as u32, 2 * g.index_count, 26 * g.vertex_count],
        vertex_format: g.vertex_format,
        reserved: [0; 28],
        slots: g.submeshes.iter().map(|s| Slot { material: s.material, value: f32::from_bits(s.unknown0) }).collect(),
    }
}

/// A material for a new material file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MaterialSpec {
    pub name: String,
    /// The colour texture's path, as the material file should name it. Empty for none.
    pub diffuse: String,
    /// The normal and gloss texture's path. Empty for none.
    pub normal: String,
    /// The reflection colour texture's path. Empty for none: the surface then reflects as
    /// paint, plastic and cloth do.
    pub specular: String,
    /// Whether the normal texture carries gloss.
    pub gloss: bool,
    /// Set for a layered material: `diffuse` is then laid over the layers as a decal.
    pub layered: Option<Layered>,
}

/// The layered part of a material: its blend texture and the layers it picks between.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layered {
    /// The blend texture's path.
    pub blend: String,
    pub layers: Vec<crate::layers::Chosen>,
}

fn element(tag: &str, pairs: &[(&str, &str)], children: Vec<Element>) -> Element {
    Element { tag: tag.to_string(), attributes: pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), children, ..Element::default() }
}

/// One layered material: the layers, the blend texture that picks between them, the
/// normal texture, and the colour texture over them as a decal.
fn layered_material(m: &MaterialSpec, layered: &Layered) -> Element {
    let mut mask = String::new();
    let mut textures = Vec::new();
    let slots = [("TexSlot3", &m.normal, "%NORMAL_MAP"), ("TexSlot9", &m.diffuse, ""), ("TexSlot12", &layered.blend, "%BLEND_MAP")];
    for (slot, file, flag) in slots {
        if !file.is_empty() {
            mask.push_str(flag);
            textures.push(element("Texture", &[("Map", slot), ("File", file.as_str()), ("TexType", "0"), ("Used", "1")], Vec::new()));
        }
    }
    if !m.diffuse.is_empty() {
        mask.push_str("%DECALS");
    }
    let number = |v: f32| format!("{}", (v * 10000.0).round() / 10000.0);
    let layers = layered
        .layers
        .iter()
        .map(|l| {
            element(
                "Layer",
                &[
                    ("Name", &format!("BaseLayer{}", l.slot)),
                    ("Path", &l.path),
                    ("Submtl", ""),
                    ("TintColor", &format!("{},{},{}", number(l.tint[0]), number(l.tint[1]), number(l.tint[2]))),
                    ("WearTint", "1,1,1"),
                    ("GlossMult", &number(l.gloss)),
                    ("WearGloss", "1"),
                    ("UVTiling", "16"),
                    ("HeightBias", "0"),
                    ("HeightScale", "1"),
                    ("PaletteTint", "0"),
                ],
                Vec::new(),
            )
        })
        .collect();
    let mut params = vec![("EmissiveMode", "0"), ("BlendMapTiling", "1"), ("PomSelfShadowStrength", "1"), ("PomDisplacement", "0"), ("RotateLayerUVs", "0"), ("PomHeightBias", "1")];
    if !m.diffuse.is_empty() {
        params.extend([("StencilOpacity", "1"), ("DiffuseDecalGloss", "110"), ("DiffuseDecalSpec", "0.04,0.04,0.04"), ("StencilDiffuseColor", "1,1,1"), ("StencilDiffuseBreakup", "0.5")]);
        params.extend([("StencilTiling", "1"), ("StencilBreakupTiling", "10"), ("StencilDiffuseColor3", "1,1,1"), ("StencilDiffuseColor2", "1,1,1"), ("StencilTintOverride", "0")]);
    }
    element(
        "Material",
        &[
            ("Name", m.name.as_str()),
            ("MtlFlags", "50331776"),
            ("MatTemplate", ""),
            ("MatSubTemplate", ""),
            ("Shader", "LayerBlend_V2"),
            ("StringGenMask", mask.as_str()),
            ("SurfaceType", ""),
            ("Diffuse", "1,1,1"),
            ("Specular", "1,1,1"),
            ("Emissive", "0,0,0"),
            ("Opacity", "1"),
            ("Shininess", "255"),
            ("vertModifType", "0"),
        ],
        vec![element("Textures", &[], textures), element("MatLayers", &[], layers), element("PublicParams", &params, Vec::new())],
    )
}

/// A material file with one plain lit material per entry. A submesh's material number is
/// its entry's position.
pub fn material_file(materials: &[MaterialSpec]) -> Element {
    let attrs = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let mut list = Element { tag: "SubMaterials".to_string(), ..Element::default() };
    for m in materials {
        if let Some(layered) = &m.layered {
            list.children.push(layered_material(m, layered));
            continue;
        }
        let mut mask = String::new();
        let mut textures = Element { tag: "Textures".to_string(), ..Element::default() };
        let slots = [("TexSlot1", &m.diffuse, ""), ("TexSlot2", &m.normal, "%NORMAL_MAP"), ("TexSlot4", &m.specular, "%SPECULAR_MAP")];
        for (slot, file, flag) in slots {
            if file.is_empty() {
                continue;
            }
            mask.push_str(flag);
            textures.children.push(Element {
                tag: "Texture".to_string(),
                attributes: attrs(&[("Map", slot), ("File", file.as_str()), ("TexType", "0"), ("Used", "1")]),
                ..Element::default()
            });
        }
        list.children.push(Element {
            tag: "Material".to_string(),
            attributes: attrs(&[
                ("Name", m.name.as_str()),
                ("MtlFlags", "50331776"),
                ("MatTemplate", ""),
                ("MatSubTemplate", ""),
                ("Shader", "Illum"),
                ("StringGenMask", mask.as_str()),
                ("SurfaceType", ""),
                ("Diffuse", "1,1,1"),
                // The texture holds the reflection colour itself; without one, 4% is what
                // surfaces that are not metal reflect.
                ("Specular", if m.specular.is_empty() { "0.04,0.04,0.04" } else { "1,1,1" }),
                ("Emissive", "0,0,0"),
                ("Opacity", "1"),
                // The gloss texture is scaled by this, so it is left whole when there is one.
                ("Shininess", if m.gloss { "255" } else { "128" }),
                ("vertModifType", "0"),
            ]),
            children: vec![textures],
            ..Element::default()
        });
    }
    Element {
        tag: "Material".to_string(),
        attributes: attrs(&[("MtlFlags", "256"), ("MatTemplate", ""), ("MatSubTemplate", ""), ("vertModifType", "0")]),
        children: vec![list],
        ..Element::default()
    }
}

/// The two files of a skinned mesh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinFiles {
    /// The `.skin` file: flags, bones, material name and mesh info.
    pub main: Vec<u8>,
    /// The `.skinm` file: the geometry.
    pub companion: Vec<u8>,
}

/// The mesh info chunk of a skinned mesh: as a static mesh's, with the stream count, the
/// distances and the byte sizes left at zero.
pub fn skin_mesh_info(g: &Geometry) -> MeshInfo {
    MeshInfo { flags: 0, unknown_f: [0.0; 2], unknown_u: [0; 3], ..mesh_info(g, 0.0) }
}

/// Build a skinned mesh with no lower detail levels. The mesh's bone numbers index
/// `skeleton`'s bones; every bone is written, used or not. `material` is the material
/// file's name as the mesh should refer to it, without an extension.
pub fn skin_files(mesh: &Mesh, skeleton: &crate::skeleton::Skeleton, material: &str) -> Result<SkinFiles> {
    let count = mesh.positions.len();
    if mesh.joints.len() != count || mesh.weights.len() != count {
        return Err(Error::new(0, "the mesh has no bone weights on every vertex"));
    }
    if let Some(problem) = skeleton.problems().first() {
        return Err(Error::new(0, problem.clone()));
    }
    for (j, w) in mesh.joints.iter().zip(&mesh.weights) {
        if w.iter().map(|&v| v as u32).sum::<u32>() != 255 {
            return Err(Error::new(0, "a vertex's bone weights do not sum to 255"));
        }
        if (0..8).any(|i| w[i] != 0 && j[i] as usize >= skeleton.bones.len()) {
            return Err(Error::new(0, "a vertex is weighted to a bone the skeleton lacks"));
        }
    }
    let laid = prepare(mesh)?;
    let triangles: usize = laid.parts.iter().map(|p| p.indices.len() / 3).sum();
    let surface: f32 = laid.parts.iter().map(|p| areas(&laid, p).0).sum();
    if triangles == 0 {
        return Err(Error::new(0, "the mesh has no triangles"));
    }
    // Shipped skinned meshes hold a word close to 0.55 of the mean triangle area (0.33 to
    // 0.68 across them). What reads it is not known.
    let geometry = skin_geometry(&SkinSpec {
        mesh: &laid,
        distance_squared: 0.55 * surface / triangles as f32,
        full_areas: None,
        separate_normals: false,
    })?;
    let info = skin_mesh_info(&geometry);
    let material_name = MaterialName { name: material.to_string(), reserved: [0; 32], slots: info.slots.clone() };

    let mut bones = skeleton.clone();
    // Shipped files repeat the material name after bone names that end on a multiple of 8.
    let names_end = 4 + 68 * bones.bones.len() + bones.bones.iter().map(|b| b.name.len() + 1).sum::<usize>();
    bones.trailing_material = (names_end % 8 == 0).then(|| material.to_string());

    let chunk = |kind: u32, data: Vec<u8>| Chunk { kind, version: 0x900, offset: 0, data };
    let main = Container {
        version: crate::container::VERSION,
        chunks: vec![
            chunk(names::EXPORT_FLAGS, ExportFlags { words: [0, 1, 3, 0], identifier: None }.write()),
            chunk(names::COMPILED_BONES, bones.write()),
            chunk(names::MATERIAL_NAME, material_name.write()?),
            chunk(names::MESH_INFO, info.write()),
        ],
    };
    let companion = Container { version: crate::container::VERSION, chunks: vec![chunk(names::GEOMETRY, geometry.write())] };
    Ok(SkinFiles { main: main.write(), companion: companion.write() })
}

/// An animation database file (`.dba`) holding `motions`, whose clips are named under `folder`.
pub fn animation_file(motions: &[crate::anim::Motion], folder: &str) -> Result<Vec<u8>> {
    let (data, index) = crate::anim::database(motions, folder)?;
    let file = Container {
        version: crate::container::VERSION,
        chunks: vec![
            Chunk { kind: names::CLIP_DATA, version: 0x900, offset: 0, data: data.write()? },
            Chunk { kind: names::CLIP_INDEX, version: 0x902, offset: 0, data: index.write() },
        ],
    };
    Ok(file.write())
}

/// A single-clip file (`.caf`) holding `motion`, which the engine plays from a loose file
/// once the animation header image has a record for its path with no database.
pub fn clip_file(motion: &crate::anim::Motion) -> Result<Vec<u8>> {
    let (facts, block) = crate::anim::single(motion)?;
    let file = Container {
        version: crate::container::VERSION,
        chunks: vec![
            Chunk { kind: names::SINGLE_CLIP_INFO, version: 0x901, offset: 0, data: facts },
            Chunk { kind: names::SINGLE_CLIP, version: 0x900, offset: 0, data: block },
        ],
    };
    Ok(file.write())
}

/// The two files of a static mesh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticFiles {
    /// The `.cgf` file: flags, material name, detail distances, node tree and mesh info.
    pub main: Vec<u8>,
    /// The `.cgfm` file: geometry and draw list.
    pub companion: Vec<u8>,
}

/// Build a static mesh with one node and no lower detail levels.
///
/// `name` is the node's name; `material` is the material file's name as the mesh should
/// refer to it, without an extension.
///
/// Not written, because their layout is not known yet: the collision chunk shipped files
/// carry, and lower detail levels.
pub fn static_files(mesh: &Mesh, name: &str, material: &str) -> Result<StaticFiles> {
    let laid = prepare(mesh)?;
    let triangles: usize = laid.parts.iter().map(|p| p.indices.len() / 3).sum();
    let surface: f32 = laid.parts.iter().map(|p| areas(&laid, p).0).sum();
    if triangles == 0 {
        return Err(Error::new(0, "the mesh has no triangles"));
    }
    // Shipped files hold a switch distance whose square is close to a tenth of the mean
    // triangle area. That ratio was measured on one mesh and is a starting point only.
    let lod_distance = (0.097 * surface / triangles as f32).sqrt();
    let geometry = static_geometry(&StaticSpec { mesh: &laid, lod_distance, full_areas: None })?;
    let info = mesh_info(&geometry, lod_distance);

    let mut tail = Writer::new();
    tail.f32(lod_distance * lod_distance);
    tail.u32(0);
    tail.u32(0);
    tail.u32(triangles as u32);
    tail.u32(geometry.vertex_count);
    tail.u16(0);
    tail.bytes(&[0, geometry.submeshes.len() as u8, 1, 0, 0, 1]);
    tail.f32(1.0);
    let identity = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let mut footer = Writer::new();
    for v in [-1.0, -1.0, 0.0, -1.0, -1.0, 0.0] {
        footer.f32(v);
    }
    footer.bytes(&[0, 1, 0, 0, 0, 0, 0, 0]);
    let mut tree = NodeTree {
        h0: 0,
        geometry_nodes: 1,
        h6: 1,
        h7: 0,
        nodes: vec![Node {
            name: name.to_string(),
            head: [0; 32],
            world_to_node: identity,
            node_to_world: identity,
            scale: [0.0; 3],
            id: crate::crc::crc32(name.as_bytes()),
            unknown: 0xFFFF,
            parent: None,
            kind: 0,
            box_min: geometry.model_min,
            box_max: geometry.model_max,
            tail: tail.out.try_into().expect("the node tail is 32 bytes"),
        }],
        footer: footer.out.try_into().expect("the footer is 32 bytes"),
        indices: Vec::new(),
        materials: geometry.submeshes.iter().map(|s| s.material).collect(),
        rest: Vec::new(),
    };
    tree.rest = vec![0; (8 - tree.write().len() % 8) % 8];

    let material_name = MaterialName {
        name: material.to_string(),
        reserved: [0; 32],
        slots: info.slots.clone(),
    };
    let geometry_bytes = geometry.write();
    // The identifier's meaning is not known; a checksum of the geometry keeps it stable
    // for the same mesh and different for different ones.
    let mut identifier = [0u8; 16];
    for (i, piece) in identifier.chunks_exact_mut(4).enumerate() {
        let quarter = geometry_bytes.len() / 4;
        piece.copy_from_slice(&crate::crc::crc32(&geometry_bytes[i * quarter..]).to_le_bytes());
    }
    let chunk = |kind: u32, data: Vec<u8>| Chunk { kind, version: 0x900, offset: 0, data };
    let main = Container {
        version: crate::container::VERSION,
        chunks: vec![
            chunk(names::EXPORT_FLAGS, ExportFlags { words: [0, 1, 3, 0], identifier: Some(identifier) }.write()),
            chunk(names::MATERIAL_NAME, material_name.write()?),
            chunk(
                names::LOD_DISTANCE,
                LodDistance { count: 0, distances: [lod_distance; 6], unknown: 0x0010_0100, reserved: [0; 16] }.write(),
            ),
            chunk(names::NODE_MESH_COMBOS, tree.write()),
            chunk(names::MESH_INFO, info.write()),
        ],
    };
    let companion = Container {
        version: crate::container::VERSION,
        chunks: vec![chunk(names::GEOMETRY, geometry_bytes), chunk(names::DRAW_LIST, draw_list(&geometry))],
    };
    Ok(StaticFiles { main: main.write(), companion: companion.write() })
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Two triangles sharing an edge, on two materials, given out of material order.
    fn quad() -> Mesh {
        Mesh {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            parts: vec![
                Part { material: 5, node: 0, indices: vec![0, 2, 3] },
                Part { material: 2, node: 0, indices: vec![0, 1, 2] },
            ],
            ..Mesh::default()
        }
    }

    #[test]
    fn each_part_carries_its_sub_material_in_its_alpha() {
        // Without colours: white, alpha 255 less the sub-material, on the part's own copies.
        let m = prepare(&quad()).unwrap();
        for part in &m.parts {
            for &i in &part.indices {
                assert_eq!(m.colors[i as usize], [255, 255, 255, 255 - part.material as u8]);
            }
        }
        // With colours: the colour stays and the alpha is replaced, and counted when it was
        // the source's own.
        let mut q = quad();
        q.colors = vec![[10, 20, 30, 255], [40, 50, 60, 7], [70, 80, 90, 255], [1, 2, 3, 255]];
        let mut laid = prepare(&q).unwrap();
        assert_eq!(alpha_from_material(&mut laid), 1);
        let part = laid.parts.iter().find(|p| p.material == 2).unwrap();
        let second = laid.colors[part.indices[1] as usize];
        assert_eq!(second, [40, 50, 60, 253]);
        assert_eq!(material_alpha(300), 0);
    }

    #[test]
    fn prepare_orders_parts_and_copies_shared_vertices() {
        let m = prepare(&quad()).unwrap();
        assert_eq!(m.parts.iter().map(|p| p.material).collect::<Vec<_>>(), vec![2, 5]);
        assert_eq!(m.positions.len(), 6);
        assert_eq!(m.parts[0].indices, vec![0, 1, 2]);
        assert_eq!(m.parts[1].indices, vec![3, 4, 5]);
        assert_eq!(m.normals, vec![[0.0, 0.0, 1.0]; 6]);
        assert_eq!(m.tangents[0], [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(m.bitangents[0], [0.0, 1.0, 0.0]);
        assert_eq!(m.normal_agreement(), Some(1.0));
    }

    #[test]
    fn mirrored_uvs_flip_the_side() {
        let mut q = quad();
        for uv in &mut q.uvs {
            uv[0] = -uv[0];
        }
        let m = prepare(&q).unwrap();
        assert_eq!(m.tangents[0], [-1.0, 0.0, 0.0, -1.0]);
    }

    #[test]
    fn prepare_refuses_bad_indices() {
        let mut q = quad();
        q.parts[0].indices = vec![0, 1, 9];
        assert!(prepare(&q).is_err());
        q.parts[0].indices = vec![0, 1];
        assert!(prepare(&q).is_err());
    }

    #[test]
    fn built_geometry_decodes_to_the_same_mesh() {
        let m = prepare(&quad()).unwrap();
        let g = static_geometry(&StaticSpec { mesh: &m, lod_distance: 0.5, full_areas: None }).unwrap();
        assert!(g.problems().is_empty());
        assert_eq!(f32::from_bits(g.unknown), 0.25);
        assert_eq!(f32::from_bits(g.submeshes[0].unknown0), 1.0);
        assert_eq!(f32::from_bits(g.submeshes[0].unknown1), 0.5);
        let back = Mesh::decode(&Geometry::parse(&g.write()).unwrap()).unwrap();
        assert_eq!(back.parts, m.parts);
        assert_eq!(back.uvs, m.uvs);
        for (a, b) in back.positions.iter().zip(&m.positions) {
            assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-4));
        }
        assert_eq!(back.normal_agreement(), Some(1.0));
        let info = mesh_info(&g, 0.5);
        assert_eq!(info.unknown_u, [96, 12, 156]);
        assert_eq!(info.slots.len(), 2);
        assert_eq!(draw_list(&g).len() % 8, 0);
    }

    #[test]
    fn built_files_read_back_clean() {
        let files = static_files(&quad(), "quad", "quad").unwrap();
        let main = Container::parse(&files.main).unwrap();
        assert_eq!(main.write(), files.main);
        let kinds: Vec<u32> = main.chunks.iter().map(|c| c.kind).collect();
        assert_eq!(kinds, vec![names::EXPORT_FLAGS, names::MATERIAL_NAME, names::LOD_DISTANCE, names::NODE_MESH_COMBOS, names::MESH_INFO]);
        let tree = NodeTree::parse(&main.find(names::NODE_MESH_COMBOS).unwrap().data).unwrap();
        assert_eq!(tree.nodes[0].name, "quad");
        assert_eq!(tree.materials, vec![2, 5]);
        let name = MaterialName::parse(&main.find(names::MATERIAL_NAME).unwrap().data).unwrap();
        assert_eq!(name.name, "quad");
        let companion = Container::parse(&files.companion).unwrap();
        let g = Geometry::parse(&companion.find(names::GEOMETRY).unwrap().data).unwrap();
        assert!(g.problems().is_empty());
        assert_eq!(draw_list(&g), companion.find(names::DRAW_LIST).unwrap().data);
        assert_eq!(files, static_files(&quad(), "quad", "quad").unwrap());
    }

    #[test]
    fn material_file_lists_materials_in_order() {
        let specs = vec![
            MaterialSpec { name: "paint".to_string(), diffuse: "textures/paint_diff.tif".to_string(), ..MaterialSpec::default() },
            MaterialSpec { name: "glass".to_string(), ..MaterialSpec::default() },
        ];
        let tree = crate::xmlb::parse(&crate::xmlb::write(&material_file(&specs))).unwrap();
        let list = tree.child("SubMaterials").unwrap();
        assert_eq!(list.children[0].attribute("Name"), Some("paint"));
        assert_eq!(list.children[1].attribute("Name"), Some("glass"));
        let texture = &list.children[0].child("Textures").unwrap().children[0];
        assert_eq!(texture.attribute("File"), Some("textures/paint_diff.tif"));
        assert!(list.children[1].child("Textures").unwrap().children.is_empty());
    }

    #[test]
    fn a_layered_material_names_its_layers_and_blend_texture() {
        let chosen = |slot, path: &str| crate::layers::Chosen { slot, path: path.to_string(), tint: [0.5, 0.25, 1.0], gloss: 0.8 };
        let spec = MaterialSpec {
            name: "plate".to_string(),
            diffuse: "plate_diff.tif".to_string(),
            normal: "plate_ddna.tif".to_string(),
            layered: Some(Layered { blend: "plate_blend.tif".to_string(), layers: vec![chosen(4, "materials/layers/a.mtl"), chosen(1, "materials/layers/b.mtl")] }),
            ..MaterialSpec::default()
        };
        let tree = crate::xmlb::parse(&crate::xmlb::write(&material_file(&[spec]))).unwrap();
        let plate = &tree.children[0].children[0];
        assert_eq!(plate.attribute("Shader"), Some("LayerBlend_V2"));
        assert_eq!(plate.attribute("StringGenMask"), Some("%NORMAL_MAP%BLEND_MAP%DECALS"));
        let slots: Vec<_> = plate.child("Textures").unwrap().children.iter().map(|t| t.attribute("Map").unwrap()).collect();
        assert_eq!(slots, ["TexSlot3", "TexSlot9", "TexSlot12"]);
        let layers = &plate.child("MatLayers").unwrap().children;
        assert_eq!(layers[0].attribute("Name"), Some("BaseLayer4"));
        assert_eq!(layers[1].attribute("Path"), Some("materials/layers/b.mtl"));
        assert_eq!(layers[1].attribute("TintColor"), Some("0.5,0.25,1"));
        assert_eq!(layers[1].attribute("GlossMult"), Some("0.8"));
    }

    #[test]
    fn a_material_with_metal_names_its_reflection_texture() {
        let spec = MaterialSpec {
            name: "plate".to_string(),
            diffuse: "plate_diff.tif".to_string(),
            normal: "plate_ddna.tif".to_string(),
            specular: "plate_spec.tif".to_string(),
            gloss: true,
            layered: None,
        };
        let tree = material_file(&[spec, MaterialSpec { name: "cloth".to_string(), ..MaterialSpec::default() }]);
        let (plate, cloth) = (&tree.children[0].children[0], &tree.children[0].children[1]);
        assert_eq!(plate.attribute("StringGenMask"), Some("%NORMAL_MAP%SPECULAR_MAP"));
        assert_eq!(plate.attribute("Specular"), Some("1,1,1"));
        assert_eq!(plate.attribute("Shininess"), Some("255"));
        let slots: Vec<_> = plate.child("Textures").unwrap().children.iter().map(|t| t.attribute("Map").unwrap()).collect();
        assert_eq!(slots, ["TexSlot1", "TexSlot2", "TexSlot4"]);
        assert_eq!(cloth.attribute("Specular"), Some("0.04,0.04,0.04"));
        assert_eq!(cloth.attribute("Shininess"), Some("128"));
    }

    #[test]
    fn a_new_page_starts_when_a_part_passes_the_first() {
        // 3 parts of 30,000 separate vertices each: the third does not fit the first page.
        let per = 30_000u32;
        let mut mesh = Mesh::default();
        for part in 0..3u16 {
            let first = mesh.positions.len() as u32;
            for i in 0..per {
                mesh.positions.push([i as f32 * 0.001, part as f32, (i % 3) as f32]);
            }
            mesh.parts.push(Part { material: part, node: 0, indices: (first..first + per).collect() });
        }
        let m = prepare(&mesh).unwrap();
        let g = static_geometry(&StaticSpec { mesh: &m, lod_distance: 1.0, full_areas: None }).unwrap();
        assert_eq!(g.submeshes.iter().map(|s| s.page_base).collect::<Vec<_>>(), vec![0, 0, 60_000]);
        assert!(g.problems().is_empty());
    }
}
