//! Layered materials: a surface built from up to four base layers, each a shared material
//! file from a layer library, chosen across the surface by a blend picture, with a wear
//! layer under each that a wear picture uncovers.
//!
//! What is known from stored materials and their meshes: in the blend picture red means
//! base layer 1, green layer 2 and blue layer 3, and where it is black the surface is layer
//! 4. A layer file gives a colour, a reflection colour and a gloss, each with an optional
//! tiling texture; its tint mode says what a use's tint colours: nothing (0), the colour
//! (1) or the reflection (2, which is what metals use).
//!
//! Taken on likelihood, not proved: the wear picture is light where the surface is intact
//! and dark where the wear layer shows.

use std::path::{Path, PathBuf};

use crate::dds::Image;
use crate::xmlb::Element;

/// What one layer file looks like, averaged over its textures. Colours are linear.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub colour: [f32; 3],
    pub reflection: [f32; 3],
    /// 0 for matte to 1 for mirror smooth.
    pub gloss: f32,
    /// What a tint colours: 0 nothing, 1 the colour, 2 the reflection.
    pub tint_mode: u8,
}

impl Look {
    /// This layer as one use of it shows it: tinted, with its gloss scaled.
    pub fn used(&self, tint: [f32; 3], gloss: f32) -> Look {
        let mut out = *self;
        match self.tint_mode {
            1 => out.colour = std::array::from_fn(|k| self.colour[k] * tint[k]),
            2 => out.reflection = std::array::from_fn(|k| self.reflection[k] * tint[k]),
            _ => {}
        }
        out.gloss = (self.gloss * gloss).clamp(0.0, 1.0);
        out
    }

    fn mix(&self, other: &Look, share: f32) -> Look {
        let lerp = |a: f32, b: f32| a + (b - a) * share;
        Look {
            colour: std::array::from_fn(|k| lerp(self.colour[k], other.colour[k])),
            reflection: std::array::from_fn(|k| lerp(self.reflection[k], other.reflection[k])),
            gloss: lerp(self.gloss, other.gloss),
            tint_mode: self.tint_mode,
        }
    }
}

/// Three numbers written as `a,b,c`.
pub fn triple(text: &str) -> Option<[f32; 3]> {
    let mut parts = text.split(',').map(|p| p.trim().parse::<f32>());
    let out = [parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?];
    Some(out)
}

/// The file a path inside a material means: under any folder above `from`, with `ending`.
pub fn stored(file: &str, from: &Path, ending: &str) -> Option<PathBuf> {
    if file.is_empty() || file.starts_with('$') {
        return None;
    }
    let relative = Path::new(file).with_extension(ending);
    from.ancestors().skip(1).map(|a| a.join(&relative)).find(|p| p.is_file())
}

fn texture<'a>(material: &'a Element, slot: &str) -> Option<&'a str> {
    material.child("Textures")?.children.iter().find(|t| t.attribute("Map") == Some(slot))?.attribute("File")
}

/// The mean of a stored texture's channels, 0 to 1 as stored.
fn mean(head: &Path) -> Option<[f32; 4]> {
    let image = crate::dds::read_split(head).ok()?.preview(16).ok()?;
    let mut sum = [0.0f32; 4];
    for p in image.rgba.chunks_exact(4) {
        for k in 0..4 {
            sum[k] += p[k] as f32;
        }
    }
    Some(sum.map(|s| s / (255.0 * (image.width * image.height) as f32)))
}

/// Read a layer file.
pub fn look(file: &Path) -> Option<Look> {
    let tree = crate::xmlb::parse(&std::fs::read(file).ok()?).ok()?;
    let table = crate::shade::srgb_to_linear();
    let mut colour = triple(tree.attribute("Diffuse")?)?;
    let reflection = triple(tree.attribute("Specular")?)?;
    let mut gloss = tree.attribute("Shininess").and_then(|s| s.parse::<f32>().ok()).unwrap_or(255.0) / 255.0;
    if let Some(m) = texture(&tree, "TexSlot1").and_then(|t| stored(t, file, "dds")).and_then(|p| mean(&p)) {
        colour = std::array::from_fn(|k| colour[k] * table[(m[k] * 255.0) as usize]);
    }
    // Gloss sits in its own file beside the normal texture.
    if let Some(m) = texture(&tree, "TexSlot2").and_then(|t| stored(t, file, "dds.a")).and_then(|p| mean(&p)) {
        gloss *= m[0];
    }
    let tint_mode = tree.child("PublicParams").and_then(|p| p.attribute("TintMode")).and_then(|v| v.parse().ok()).unwrap_or(0);
    Some(Look { colour, reflection, gloss, tint_mode })
}

/// The layers a layered material names, as they are used: base layers 1 to 4, then wear
/// layers 1 to 4; nothing where one is not named or its file is not found.
fn used_layers(material: &Element, material_file: &Path) -> [Option<Look>; 8] {
    let mut out = [None; 8];
    let Some(list) = material.child("MatLayers") else { return out };
    for layer in &list.children {
        let name = layer.attribute("Name").unwrap_or("");
        let slot = match (name.strip_prefix("BaseLayer"), name.strip_prefix("WearLayer")) {
            (Some(n), _) => n.parse::<usize>().ok().map(|n| n - 1),
            (_, Some(n)) => n.parse::<usize>().ok().map(|n| n + 3),
            _ => None,
        };
        let Some(slot) = slot.filter(|s| *s < 8) else { continue };
        let tint = layer.attribute("TintColor").and_then(triple).unwrap_or([1.0; 3]);
        let gloss = layer.attribute("GlossMult").and_then(|g| g.parse().ok()).unwrap_or(1.0);
        out[slot] = layer.attribute("Path").and_then(|p| stored(p, material_file, "mtl")).and_then(|p| look(&p)).map(|l| l.used(tint, gloss));
    }
    out
}

/// A layered material as three flat pictures no wider than `side`: its colour, its
/// reflection colour (both stored with the display curve) and its gloss. Nothing when it
/// names no layer that can be read.
pub fn flatten(material: &Element, material_file: &Path, side: usize) -> Option<(Image, Image, Vec<u8>)> {
    let layers = used_layers(material, material_file);
    let first = layers[..4].iter().flatten().next().copied()?;
    let open = |slot: &str| texture(material, slot).and_then(|t| stored(t, material_file, "dds")).and_then(|p| crate::dds::read_split(&p).ok()?.preview(side).ok());
    let (blend, wear) = (open("TexSlot12"), open("TexSlot11"));
    // A colour texture over the layers, showing by its alpha.
    let decal = open("TexSlot9").filter(|_| material.attribute("StringGenMask").is_some_and(|m| m.contains("%DECALS")));
    let (width, height) = blend.as_ref().or(wear.as_ref()).map_or((4, 4), |i| (i.width, i.height));
    let fit = |w: Image| if (w.width, w.height) == (width, height) { w } else { w.resized(width, height) };
    let (wear, decal) = (wear.map(fit), decal.map(fit));
    let table = crate::shade::srgb_to_linear();
    let byte = |c: f32| (crate::shade::linear_to_srgb(c) * 255.0 + 0.5) as u8;
    let mut colour = Image { width, height, rgba: vec![255; width * height * 4] };
    let mut reflection = colour.clone();
    let mut gloss = Vec::with_capacity(width * height);
    for i in 0..width * height {
        let worn = wear.as_ref().map_or(0.0, |w| 1.0 - w.rgba[i * 4] as f32 / 255.0);
        let layer = |n: usize| {
            let base = layers[n].unwrap_or(first);
            layers[n + 4].map_or(base, |under| base.mix(&under, worn))
        };
        // Where no channel is set the surface is layer 4; each channel lays its layer over.
        let mut look = if blend.is_some() { layer(3) } else { layer(0) };
        if let Some(blend) = &blend {
            for n in 0..3 {
                let share = blend.rgba[i * 4 + n] as f32 / 255.0;
                if share > 0.0 {
                    look = look.mix(&layer(n), share);
                }
            }
        }
        if let Some(decal) = &decal {
            let p = &decal.rgba[i * 4..i * 4 + 4];
            let show = p[3] as f32 / 255.0;
            look.colour = std::array::from_fn(|k| look.colour[k] + (table[p[k] as usize] - look.colour[k]) * show);
        }
        for k in 0..3 {
            colour.rgba[i * 4 + k] = byte(look.colour[k]);
            reflection.rgba[i * 4 + k] = byte(look.reflection[k]);
        }
        gloss.push((look.gloss.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    }
    Some((colour, reflection, gloss))
}

/// A layer library: every layer file under a folder, by the path materials name it with.
#[derive(Debug, Clone, Default)]
pub struct Library {
    pub layers: Vec<(String, Look)>,
}

/// One zone of a surface and the layer chosen to stand for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Chosen {
    /// The base layer number, 1 to 4.
    pub slot: u8,
    pub path: String,
    pub tint: [f32; 3],
    pub gloss: f32,
}

const LIBRARY_PLACE: &str = "materials/layers/";

impl Library {
    /// Read every layer file under `folder`: the files whose path holds `materials/layers/`
    /// (in any letter case), reference examples left out.
    pub fn read(folder: &Path) -> std::io::Result<Library> {
        let mut library = Library::default();
        let mut todo = vec![folder.to_path_buf()];
        while let Some(dir) = todo.pop() {
            for entry in std::fs::read_dir(&dir)? {
                let path = entry?.path();
                if path.is_dir() {
                    todo.push(path);
                    continue;
                }
                let name = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
                let Some(at) = name.rfind(LIBRARY_PLACE) else { continue };
                if !name.ends_with(".mtl") || name[at..].contains("/_") {
                    continue;
                }
                if let Some(look) = look(&path) {
                    library.layers.push((name[at..].to_string(), look));
                }
            }
        }
        library.layers.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(library)
    }

    /// The layer that comes nearest a wanted look once tinted and its gloss scaled: its
    /// number here, the tint and the gloss scale. A tint cannot brighten and a gloss scale
    /// cannot raise, so a layer that would need either is marked down; so is one with a
    /// colour cast of its own or far from the wanted gloss. Colour and gloss cannot tell
    /// paint from cloth, so a layer's name decides between layers that fit: a coloured
    /// surface is taken as painted metal, or as rubber when it is dark and matte, and bare
    /// metal as polished when it is smooth and scratched when it is not.
    pub fn pick(&self, want: &Look) -> Option<(usize, [f32; 3], f32)> {
        let bright = want.colour[0].max(want.colour[1]).max(want.colour[2]);
        let names: &[&str] = match want.tint_mode {
            2 if want.gloss > 0.7 => &["polished"],
            2 => &["scratched", "iron"],
            _ if bright < 0.03 && want.gloss < 0.45 => &["rubber_0", "rubber"],
            _ => &["painted_metal", "paint"],
        };
        let metal = want.tint_mode == 2;
        let mut best: Option<(f32, usize, [f32; 3], f32)> = None;
        for (i, (name, layer)) in self.layers.iter().enumerate() {
            let shine = layer.reflection[0].max(layer.reflection[1]).max(layer.reflection[2]);
            let fits = if metal { layer.tint_mode == 2 && shine > 0.2 } else { layer.tint_mode == 1 && shine < 0.1 };
            if !fits || layer.gloss <= 0.01 {
                continue;
            }
            let (own, wanted) = if metal { (layer.reflection, want.reflection) } else { (layer.colour, want.colour) };
            let (low, high) = (own[0].min(own[1]).min(own[2]), own[0].max(own[1]).max(own[2]));
            if low <= 0.02 {
                continue;
            }
            let raw: [f32; 3] = std::array::from_fn(|k| wanted[k] / own[k]);
            let over: f32 = raw.iter().map(|t| (t - 1.0).max(0.0)).sum();
            let scale = want.gloss / layer.gloss;
            let named = names.iter().position(|n| name.contains(n)).map_or(0.0, |at| 2.0 - at as f32);
            let cost = over * 4.0 + (scale - 1.0).max(0.0) * 2.0 + (high - low) / high + (1.0 - high) * 0.5 + (layer.gloss - want.gloss).abs() - named;
            if best.as_ref().is_none_or(|b| cost < b.0) {
                best = Some((cost, i, raw.map(|t| t.clamp(0.0, 1.0)), scale.clamp(0.0, 1.0)));
            }
        }
        best.map(|b| (b.1, b.2, b.3))
    }
}

/// One point of a surface for sorting into zones: colour as stored (0 to 1, with the
/// display curve), the metal share and the gloss.
pub type Sample = [f32; 5];

fn apart(a: &Sample, b: &Sample) -> f32 {
    let weights = [1.0, 1.0, 1.0, 1.0, 0.5];
    (0..5).map(|k| ((a[k] - b[k]) * weights[k]).powi(2)).sum()
}

/// The zone a sample belongs to: the nearest centre.
pub fn nearest(centres: &[Sample], sample: &Sample) -> usize {
    let mut best = (f32::MAX, 0);
    for (i, c) in centres.iter().enumerate() {
        let d = apart(c, sample);
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1
}

/// Sort samples into up to four zones of like colour, metal share and gloss; returns each
/// zone's centre, the largest zone first. Zones that come out alike are made one, and a
/// zone with under 1 in 200 of the samples is dropped.
pub fn zones(samples: &[Sample]) -> Vec<Sample> {
    if samples.is_empty() {
        return Vec::new();
    }
    let mean = |members: &[&Sample]| -> Sample { std::array::from_fn(|k| members.iter().map(|s| s[k]).sum::<f32>() / members.len().max(1) as f32) };
    // Start from the mean, then add the sample farthest from every centre so far.
    let mut centres = vec![mean(&samples.iter().collect::<Vec<_>>())];
    while centres.len() < 4 {
        let far = samples.iter().max_by(|a, b| apart(&centres[nearest(&centres, a)], a).total_cmp(&apart(&centres[nearest(&centres, b)], b))).expect("not empty");
        if apart(&centres[nearest(&centres, far)], far) < 0.004 {
            break;
        }
        centres.push(*far);
    }
    let mut counts = vec![0usize; centres.len()];
    for _ in 0..12 {
        let mut members: Vec<Vec<&Sample>> = vec![Vec::new(); centres.len()];
        for s in samples {
            members[nearest(&centres, s)].push(s);
        }
        for (i, m) in members.iter().enumerate() {
            counts[i] = m.len();
            if !m.is_empty() {
                centres[i] = mean(m);
            }
        }
    }
    let mut found: Vec<(usize, Sample)> = counts.into_iter().zip(centres).collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    let mut kept: Vec<(usize, Sample)> = Vec::new();
    for (count, centre) in found {
        if count * 200 < samples.len() {
            continue;
        }
        match kept.iter_mut().find(|k| apart(&k.1, &centre) < 0.006) {
            Some(like) => {
                let total = (like.0 + count) as f32;
                like.1 = std::array::from_fn(|k| (like.1[k] * like.0 as f32 + centre[k] * count as f32) / total);
                like.0 += count;
            }
            None => kept.push((count, centre)),
        }
    }
    kept.into_iter().map(|k| k.1).collect()
}

/// The look a zone's centre asks of a layer: bare metal where the metal share is over
/// half, anything else as a coloured surface that reflects as paint does.
pub fn wanted(centre: &Sample) -> Look {
    let table = crate::shade::srgb_to_linear();
    let base: [f32; 3] = std::array::from_fn(|k| table[(centre[k].clamp(0.0, 1.0) * 255.0) as usize]);
    if centre[3] > 0.5 {
        Look { colour: [0.0; 3], reflection: base, gloss: centre[4], tint_mode: 2 }
    } else {
        Look { colour: base, reflection: [0.04; 3], gloss: centre[4], tint_mode: 1 }
    }
}

/// The blend picture's colour for a zone: the largest (zone 0) is base layer 4, which
/// shows where the picture is black; the others are layers 1 to 3 on red, green and blue.
pub fn zone_slot(zone: usize) -> (u8, [u8; 3]) {
    match zone {
        0 => (4, [0, 0, 0]),
        1 => (1, [255, 0, 0]),
        2 => (2, [0, 255, 0]),
        _ => (3, [0, 0, 255]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_surface_of_two_paints_and_a_metal_sorts_into_three_zones() {
        let mut samples = Vec::new();
        for i in 0..600 {
            let wobble = (i % 7) as f32 * 0.004;
            samples.push([0.2 + wobble, 0.4, 0.2, 0.0, 0.5]);
            if i % 2 == 0 {
                samples.push([0.05, 0.05, 0.05 + wobble, 0.0, 0.3]);
            }
            if i % 3 == 0 {
                samples.push([0.8, 0.8, 0.8, 1.0, 0.9 - wobble]);
            }
        }
        let centres = zones(&samples);
        assert_eq!(centres.len(), 3);
        // Largest first: the green paint, the dark paint, the metal.
        assert!(centres[0][1] > 0.35 && centres[1][1] < 0.1 && centres[2][3] > 0.9, "{centres:?}");
        assert_eq!(nearest(&centres, &[0.82, 0.8, 0.8, 1.0, 0.85]), 2);
        assert_eq!(wanted(&centres[2]).tint_mode, 2);
        assert_eq!(wanted(&centres[0]).tint_mode, 1);
    }

    #[test]
    fn the_nearest_layer_of_the_right_kind_is_picked_and_tinted() {
        let paint = Look { colour: [0.8; 3], reflection: [0.04; 3], gloss: 0.6, tint_mode: 1 };
        let library = Library {
            layers: vec![
                ("materials/layers/a.mtl".to_string(), Look { colour: [0.1; 3], ..paint }),
                ("materials/layers/b.mtl".to_string(), paint),
                ("materials/layers/c.mtl".to_string(), Look { colour: [0.0; 3], reflection: [0.6; 3], gloss: 0.9, tint_mode: 2 }),
            ],
        };
        let (layer, tint, gloss) = library.pick(&Look { colour: [0.4, 0.2, 0.0], reflection: [0.04; 3], gloss: 0.3, tint_mode: 1 }).unwrap();
        assert_eq!(layer, 1);
        assert_eq!(tint, [0.5, 0.25, 0.0]);
        assert!((gloss - 0.5).abs() < 1e-6);
        let (layer, tint, _) = library.pick(&Look { colour: [0.0; 3], reflection: [0.6, 0.45, 0.3], gloss: 0.9, tint_mode: 2 }).unwrap();
        assert_eq!(layer, 2);
        assert!((tint[1] - 0.75).abs() < 1e-6);
    }

    #[test]
    fn a_tint_colours_what_the_layers_tint_mode_says() {
        let paint = Look { colour: [0.5; 3], reflection: [0.04; 3], gloss: 0.8, tint_mode: 1 };
        let steel = Look { tint_mode: 2, reflection: [0.6; 3], colour: [0.0; 3], ..paint };
        let plain = Look { tint_mode: 0, ..paint };
        let green = [0.0, 1.0, 0.0];
        assert_eq!(paint.used(green, 0.5), Look { colour: [0.0, 0.5, 0.0], gloss: 0.4, ..paint });
        assert_eq!(steel.used(green, 1.0).reflection, [0.0, 0.6, 0.0]);
        assert_eq!(plain.used(green, 1.0), plain);
    }

    #[test]
    fn three_numbers_are_read_from_text() {
        assert_eq!(triple("0.5, 1,0"), Some([0.5, 1.0, 0.0]));
        assert_eq!(triple("1,2"), None);
    }
}
