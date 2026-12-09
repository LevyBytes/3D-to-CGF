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
    for file in &fit.files {
        let _ = writeln!(text, "wrote {}", file.display());
    }
    fit_lines(&mut text, &fit);
    Ok(text)
}

pub fn author(skin: &Path, script: &Path, out: &Path, made_for: &Path, own_clips: &Path, played_on: Option<&Path>, other_meshes: Option<&Path>) -> Result<String, String> {
    let lines = report::author_clips(skin, script, out, made_for, played_on, other_meshes, own_clips).map_err(fail)?;
    let mut text = lines.join("\n");
    let _ = writeln!(text, "\nwrote {}, and each key pose as a clip beside it", out.display());
    Ok(text)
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
        let _ = writeln!(text, "database {path}: {clips} clips");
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
