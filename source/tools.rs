//! What each command reports, as text, so the command line, the MCP server and the window
//! say the same thing about the same work.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::report;

fn fail(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// A factor greater than zero, written as text such as 1.139.
pub fn factor(text: &str, what: &str) -> Result<f32, String> {
    text.trim().parse::<f32>().ok().filter(|f| *f > 0.0 && f.is_finite()).ok_or_else(|| format!("{what} takes a number greater than zero, such as 1.139"))
}

/// Paths given as one text: separated by ';' or new lines.
pub fn paths(text: &str) -> Vec<PathBuf> {
    text.split([';', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from).collect()
}

fn fit_lines(out: &mut String, fit: &report::FitClips) {
    for (name, before, after) in &fit.left {
        let _ = writeln!(out, "still below the ground: {name}: {before:+.3} m before, {after:+.3} m after");
    }
    let _ = writeln!(
        out,
        "{} clips in {} files; {} are not on level ground and {} are overlays, whose feet are left as they are; a foot was raised in {}; lowest point of a foot {:+.3} m before ({}), {:+.3} m after",
        fit.clips,
        fit.files.len(),
        fit.sloped,
        fit.overlays,
        fit.changed,
        fit.before,
        fit.worst,
        fit.after
    );
}

/// What `fit-clips` takes besides the mesh, the clips and the output folder.
#[derive(Default)]
pub struct FitOptions<'a> {
    pub scale: Option<f32>,
    pub rename: Option<(&'a str, &'a str)>,
    pub made_for: Option<&'a Path>,
    pub played_on: Option<&'a Path>,
    pub other_meshes: Option<&'a Path>,
    pub own_clips: Option<&'a Path>,
}

pub fn fit_clips(skin: &Path, animation: &Path, out: &Path, o: &FitOptions) -> Result<String, String> {
    let fit = report::fit_clips(skin, animation, out, o.scale, o.rename, o.made_for, o.played_on, o.other_meshes, o.own_clips).map_err(fail)?;
    let mut text = String::new();
    for rule in &fit.rules {
        let _ = writeln!(text, "rule: {rule}");
    }
    for line in &fit.replayed {
        let _ = writeln!(text, "own clip replayed: {line}");
    }
    for line in &fit.arms {
        let _ = writeln!(text, "arms: {line}");
    }
    for file in &fit.files {
        let _ = writeln!(text, "wrote {}", file.display());
    }
    fit_lines(&mut text, &fit);
    Ok(text)
}

pub fn author(skin: &Path, script: &Path, out: &Path, made_for: &Path, own_clips: &Path, played_on: Option<&Path>, other_meshes: Option<&Path>, standalone: Option<&Path>, attached: Option<&Path>) -> Result<String, String> {
    let lines = report::author_clips(skin, script, out, made_for, played_on, other_meshes, own_clips, standalone, attached).map_err(fail)?;
    let mut text = lines.join("\n");
    match standalone {
        Some(root) => {
            let stem = out.file_stem().and_then(|s| s.to_str()).unwrap_or("clips").to_ascii_lowercase();
            let _ = writeln!(text, "\nwrote each clip as a single-clip file at its path under {}, and each key pose as a clip in {}", root.display(), out.with_file_name(format!("{stem}_keys.dba")).display());
            let _ = write!(text, "the engine plays them once Animations/Animations.img has a record for each: run animation-image over {}", root.display());
        }
        None => {
            let _ = writeln!(text, "\nwrote {}, and each key pose as a clip beside it", out.display());
        }
    }
    Ok(text)
}

/// Measurements and pictures of chosen frames of a clip on a skinned mesh (see report::look).
pub fn look(skin: &Path, animation: &Path, out: &Path, clip: Option<&str>, frames: Option<&str>, own_clips: Option<&Path>, played_on: Option<&Path>) -> Result<String, String> {
    Ok(report::look(skin, animation, out, clip, frames, own_clips, played_on).map_err(fail)?.join("\n") + "\n")
}

/// A skeleton file checked against the meshes bound to it, with a corrected copy (see
/// report::check_skeleton).
pub fn check_skeleton(skeleton: &Path, out: &Path, skins: &[PathBuf], own_clips: Option<&Path>) -> Result<String, String> {
    Ok(report::check_skeleton(skeleton, out, skins, own_clips).map_err(fail)?.join("\n") + "\n")
}

/// A static mesh's helper nodes listed, or changed as a list says (see report::helpers).
pub fn helpers(model: &Path, list: Option<&Path>, out: Option<&Path>) -> Result<String, String> {
    Ok(report::helpers(model, list, out).map_err(fail)?.join("\n") + "\n")
}

/// Bones of skinned meshes worn together seen from outside through gaps (see
/// report::see_through).
pub fn see_through(skins: &[PathBuf]) -> Result<String, String> {
    Ok(report::see_through(skins).map_err(fail)?.join("\n") + "\n")
}

/// A posed static mesh put on a skeleton (see report::rig).
pub fn rig(input: &Path, plan: &Path, out: &Path) -> Result<String, String> {
    Ok(report::rig_statue(input, plan, out).map_err(fail)?.join("\n") + "\n")
}

/// A mesh's material file made from source material files (see report::material_from).
pub fn material_from(mesh: &Path, out: &Path, sources: &[PathBuf]) -> Result<String, String> {
    Ok(report::material_from(mesh, out, sources).map_err(fail)?.join("\n") + "\n")
}

/// The parts of a skinned mesh, one line each (see report::list_parts).
pub fn parts_list(skin: &Path) -> Result<String, String> {
    Ok(report::list_parts(skin).map_err(fail)?.join("\n") + "\n")
}

/// Prune, add or swap parts of a skinned mesh as a plan says (see report::edit_parts).
pub fn parts(skin: &Path, plan: &Path, out: &Path) -> Result<String, String> {
    Ok(report::edit_parts(skin, plan, out).map_err(fail)?.join("\n") + "\n")
}

pub fn package(options: &report::PackageOptions) -> Result<String, String> {
    let (files, fit, image) = report::package_all(options).map_err(fail)?;
    let mut text = String::new();
    for file in &files {
        let _ = writeln!(text, "wrote {}", file.display());
    }
    let _ = writeln!(text, "{} files written under {}", files.len(), options.out.display());
    match image {
        Some(image) => {
            let _ = writeln!(
                text,
                "animation header image: {} records of the original, then {} added for {} databases, checked",
                image.added.before,
                image.added.added,
                image.databases.len()
            );
        }
        None => {
            let _ = writeln!(text, "note: no archive given, so no Animations/Animations.img: the engine gives no id to clips without a record there");
        }
    }
    if let Some(fit) = fit {
        fit_lines(&mut text, &fit);
    }
    Ok(text)
}

pub fn reshape(source: &Path, target: &Path, mapping: &Path, out: &Path, name: &str, skins: &[PathBuf]) -> Result<String, String> {
    let r = report::reshape(source, target, mapping, out, name, skins).map_err(fail)?;
    let mut text = String::new();
    for file in &r.files {
        let _ = writeln!(text, "wrote {}", file.display());
    }
    for (mesh, vertices, followed) in &r.meshes {
        let _ = writeln!(text, "{mesh}: {vertices} vertices; {followed} of its bones are not in the mapping and follow a bone above them");
    }
    let _ = writeln!(
        text,
        "{} of {} bones moved to the mesh's skeleton; the reshaped skeleton's highest bone stands {:.3} m (it stood {:.3} m)",
        r.moved, r.bones, r.height.0, r.height.1
    );
    Ok(text)
}

pub fn animation_folder(params: &Path, out: &Path, from: &str, to: &str) -> Result<String, String> {
    let changed = report::swap_animation_folder(params, out, from, to).map_err(fail)?;
    Ok(format!("wrote {}: {changed} animation paths now start with {to}\n", out.display()))
}

pub fn animation_database(params: &Path, out: &Path, path: &str) -> Result<String, String> {
    let added = report::add_animation_database(params, out, path).map_err(fail)?;
    Ok(format!("wrote {}: its animation list {} {path}\n", out.display(), if added { "now loads" } else { "already loaded" }))
}

pub fn animation_image(original: &Path, out: &Path, data: &[PathBuf]) -> Result<String, String> {
    if data.is_empty() {
        return Err("animation-image needs at least one data folder".into());
    }
    let built = crate::clip_image::build(original, out, data)?;
    let mut text = String::new();
    for (path, clips) in &built.databases {
        if path.to_ascii_lowercase().ends_with(".caf") {
            let _ = writeln!(text, "single-clip file {path}");
        } else {
            let _ = writeln!(text, "database {path}: {clips} clips");
        }
    }
    for path in &built.added.already {
        let _ = writeln!(text, "already in the image, left as it was: {path}");
    }
    let _ = writeln!(
        text,
        "wrote {}: {} records of the original, then {} added ({} in all), checked",
        out.display(),
        built.added.before,
        built.added.added,
        built.added.before + built.added.added
    );
    Ok(text)
}

pub fn texture(file: &Path, out: &Path) -> Result<String, String> {
    report::texture_png(file, out).map(|line| line + "\n").map_err(|e| format!("{}: {e}", file.display()))
}
