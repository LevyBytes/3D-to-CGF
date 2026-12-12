//! The command line: every command, its usage text, and its exit codes. The program's one
//! executable runs this when it is given arguments; with none it opens the window.

use std::path::Path;
use std::process::ExitCode;

use crate::{report, tools};

/// Write to standard output; when the reader has gone away (a closed pipe), stop quietly.
fn out(text: std::fmt::Arguments) {
    use std::io::Write;
    if std::io::stdout().write_fmt(text).is_err() {
        std::process::exit(0);
    }
}

// The standard macros panic on a closed pipe; these stand in for them in this file.
macro_rules! print {
    ($($arg:tt)*) => { out(format_args!($($arg)*)) };
}
macro_rules! println {
    ($($arg:tt)*) => { out(format_args!("{}\n", format_args!($($arg)*))) };
}

const USAGE: &str = "\
3dtocgf: read, check and round-trip #ivo mesh containers

Usage:
  3dtocgf inspect <file>         Print the structure of a container file. For a .cgf,
                               .cga or .skin file, its geometry companion (the same
                               name with an m added) is printed too when present.
  3dtocgf round-trip <path>      Read every container under a folder (or one file),
                               write it back and count how many are byte identical.
  3dtocgf list <file.blend>      List the collections a .blend file holds, with how many
                               objects each has.
  3dtocgf convert <file> <out folder> [--skeleton <file.chr> [--bones <mapping.txt>]]
                               Convert a Wavefront OBJ, binary glTF (.glb) or .blend model
                               (with --collection) into a
                               .cgf and .cgfm, or a .skin and .skinm when it has a skin,
                               with a .mtl, split .dds textures and a .dba of its
                               animations, then read them back and report how they
                               compare. With a skeleton, a skinned model is moved onto
                               that skeleton's bones; the mapping of bones is guessed
                               from their names unless a mapping file is given.
  3dtocgf map-bones <file> <file.chr> <mapping.txt>
                               Write the guessed mapping of a skinned model's bones onto
                               a skeleton, to check and correct before converting.
  3dtocgf export-glb <file> <out.glb> [animation.dba]
                               Write a mesh as a binary glTF file for viewing. Either
                               file of the pair may be named. Skinned meshes keep their
                               bones and weights; a .chr skeleton becomes a stick figure.
                               With an animation database, its clips are added.
  --collection <name>          With convert, map-bones and export-glb: the collection to
                               take from a .blend file. The file is read directly; no
                               other program is needed.
  --texture-folder <path>      With convert: the folder the textures will sit in where the
                               files are used, written before each texture's name in the
                               material file, for example objects/props/crate/textures.
  --height <metres>            With convert: how tall the model should stand, from the
                               ground to its top. A static mesh is scaled to it. A mesh
                               moved onto a skeleton keeps the skeleton's size: the factor
                               to scale it by where it is placed is reported, and a second
                               set of files (<name>_tall) is written at the height on an
                               enlarged copy of the skeleton.
  --layers <folder>            With convert: a folder that holds a layer library (layer files
                               under materials/layers). Each textured material then becomes
                               a layered material built from those layers, in place of a
                               plain one with its own colour texture.
  --materials <a.mtl;b.mtl>    With convert: source material files. Each material is taken,
                               by name, from the first source that has it, with its textures
                               and settings, in the mesh's order. Names no source has are
                               written as made from the model, with a warning.
  --body <body.skin>           With convert of a skinned model: put a body under it, such as
                               under armour made without one. The body must hang only on
                               bones the model's skeleton has (reshape puts one made for
                               another skeleton on it); its material file gives its
                               sub-materials. Convert of a skinned model warns of bones seen
                               from outside through gaps.
  3dtocgf rig <posed model> <plan.txt> <out.glb>
                               Put a posed static mesh (.glb or .obj; a statue baked from
                               skinned meshes) on a skeleton. Plan lines: skeleton
                               <file.chr>, and match <material> with <mesh.skin> [<its
                               material>] for each part made from a skinned mesh, matched
                               by texture coordinates. The matches give the pose; every
                               vertex is weighted and carried back to rest. Writes a skinned
                               .glb for convert.
  3dtocgf see-through <mesh.skin>...
                               List the bones of skinned meshes worn together (on one
                               skeleton) that can be seen from outside through gaps, square
                               to the bone: the share of directions and which way.
  3dtocgf reshape <mesh skeleton.chr> <animated skeleton.chr> <mapping.txt> <out folder> <name> <mesh.skin>...
                               Put skinned meshes made for one skeleton onto a copy of
                               another, reshaped to fit them: the copy keeps the animated
                               skeleton's bone names and rest directions, with each mapped
                               bone moved to where the mesh's bone sits, so that skeleton's
                               animations move the meshes without twisting them. Writes
                               <name>_skeleton.chr and each mesh under its own name; the
                               meshes keep their vertices and material names.
  3dtocgf fit-clips <mesh.skin> <animation.dba or folder> <out folder> [--scale <factor>]
                               Write copies of animation databases in which the feet of a
                               skinned mesh stay above the ground: where a foot would pass
                               below it, that ankle is raised and the knee bent to suit.
                               With --scale, the places bones move to are multiplied by
                               the factor, for a mesh on an enlarged copy of the skeleton.
                               With --rename <from>=<to>, clip names that start with
                               <from> start with <to> instead, for a folder of their own.
                               With --made-for <skeleton.chr>, the skeleton the clips were
                               made for, the places bones move to are carried over to a
                               mesh on a reshaped copy of it (see reshape); a mesh on a
                               skeleton of its own that shares bone names but rests in
                               other directions has each clip carried over bone by bone.
                               With --played-on <skeleton.chr>, the skeleton file the
                               clips are played on, when it has more bones than the mesh
                               hangs on: the clips are made for all of its bones. With
                               --other-meshes <folder> as well, other meshes worn on that
                               skeleton: bones only they hang on stay where they have them.
                               With --own-clips <folder>, the skeleton's own clips: bones
                               the carried clips lack (muscle bones) are keyed by the
                               rules those clips show them to follow.
  3dtocgf package <converted folder> <name> <out folder> <place> <skeleton.chrparams>
                [<animation folder> <its path in use>] [--scale <factor>] [--archive <.p4k>]
                               Lay converted files out ready to use under <out folder>: the
                               mesh, material and textures under <place> (a path such as
                               Objects/Characters/hero) with texture paths in full, and a
                               character definition (.cdf). When the conversion wrote an
                               enlarged set (--height), also a definition on the enlarged
                               skeleton, its parameters file pointing at an animation
                               folder of its own (Animations/Characters/<name>), and the
                               given animation databases fitted to the mesh's feet,
                               enlarged by --scale and renamed into that folder. With
                               --archive (or an Animations.img), also the animation header
                               image with a record for every clip under <out folder>.
  3dtocgf author <mesh.skin> <script.txt> <out.dba> --made-for <skeleton.chr>
        --own-clips <folder> [--played-on <skeleton.chr>] [--other-meshes <folder>]
        [--standalone <data folder>] [--attached <skeleton.chr>]
                               Make clips from a script of key poses: where the hips,
                               hands and feet are on which frames, how the spine and head
                               bend, which way a held shaft points. Poses can start from
                               frames of the skeleton's own clips. Muscle bones follow by
                               the rules of --own-clips. The script's words are in the
                               README. With --standalone, each clip is written as a
                               single-clip file (.caf) at its path under the data folder,
                               in place of the database, for loose files. --attached
                               adds a joined skeleton's bones (a head's, for the jaw).
  3dtocgf look <mesh.skin> <animation> <out folder> [--clip <name>] [--frames 0,10,20]
        [--own-clips <folder>] [--played-on <skeleton.chr>]
                               Look at a clip on a mesh without the game: for chosen
                               frames (five spread over the clip by default), where the
                               hips, head, hands and feet are and how low and high the
                               mesh goes, and a picture of each (front and side, with the
                               ground); then each limb's joints, reach and warnings.
  3dtocgf check-skeleton <skeleton.chr> <out.chr> <mesh.skin>... [--own-clips <folder>]
                               List the bones the skeleton file rests otherwise than the
                               meshes are bound to them, which bend the meshes under clips
                               that do not key those bones, and write a copy of the
                               skeleton file with them resting where the meshes are bound.
  3dtocgf material-from <mesh> <out.mtl> <source.mtl>...
                               Write a material file for a mesh (.skin or .cgf) from
                               source material files: each sub-material of the mesh's own
                               material file, in its order, taken by name from the first
                               source that has it, with its textures and settings.
  3dtocgf helpers <model.cgf> [<list.txt> <out.cgf>]
                               List a static mesh's helper nodes (grip points and the
                               like), or add, replace and remove them as the list says:
                               <name> <x> <y> <z> [<forward> <right> <left turn>],
                               <name> from <other.cgf> [<its name>], or -<name>.
  3dtocgf parts <mesh.skin>     List a skinned mesh's parts: each sub-material and the
                               largest connected pieces, with the bones they hang on.
  3dtocgf parts <mesh.skin> <plan.txt> <out.skin>
                               Prune parts, add parts of other skinned meshes, or swap
                               one for the other, as the plan says (words in the README).
                               An added part keeps its skinning and is carried onto this
                               mesh's skeleton by its bones; missing bones and
                               sub-materials are added.
  3dtocgf animation-folder <skeleton.chrparams> <out.chrparams> <from> <to>
                               Write a copy of a skeleton parameters file whose animation
                               paths that start with <from> start with <to> instead.
  3dtocgf animation-database <skeleton.chrparams> <out.chrparams> <path>
                               Write a copy of a skeleton parameters file whose animation
                               list also loads the animation databases at <path>, a file or
                               a pattern such as Animations/Characters/<name>/*/*.dba.
  3dtocgf animation-image <original> <out.img> <data folder>...
                               Write a copy of the animation header image with a record
                               for every clip of every animation database (.dba) under the
                               data folders, so the engine gives those clips ids. <original>
                               is an Animations.img, or a .p4k archive to read it from
                               (read only). The image's own records stay as they are.
  3dtocgf own-skeleton <data> <skeleton.chr> <new name> <out folder> [--params <file>]
        [--character <stock.cdf>] [--character-name <name>]
                               Give a stock character a skeleton of its own name, so a
                               changed parameters file is added beside the game's data
                               instead of replacing it. <data> is the game's archive (.p4k,
                               read only) or a data folder; <skeleton.chr> and --character
                               are paths in it. Writes <new name>.chr (the stock bytes),
                               <new name>.chrparams (--params, or the stock one) and a copy
                               of --character on the new skeleton. Refuses names the game's
                               data already holds.
  3dtocgf character-definition <out folder> <path.cdf> <skeleton.chr> <mesh.skin[=material]>...
        [--source <data>]      Write a character definition from scratch: the skeleton and
                               the skinned meshes on it, by their paths in the data, each
                               with its material (after =, or the .mtl of its name beside
                               it). With --source (the game's archive or a data folder),
                               every file named must exist there or under <out folder>, and
                               the definition's own name must be new. With --pendulum
                               <prefix>[;<prefix>], each bone of the skeleton (read under
                               <out folder>) whose name begins so swings as a pendulum,
                               set by its place along its chain. With --proxies
                               <bone>[;<bone>], a collision proxy on each bone, fitted to
                               the flesh of the meshes (under <out folder>) that hangs on
                               it; the pendulums collide with them, and a check names
                               strand bones that start inside a proxy (never pushed out of
                               it) and flesh within a strand's reach no proxy covers.
  3dtocgf collisions <data folder> <archive.p4k>
                               List the files of a data folder whose names the archive
                               already holds; a mounted pack would leave those unused.
  3dtocgf pak build <data folder> <out.pak> [--prefix Data] [--against <archive.p4k>] [--skip-held]
                               Pack every file under a data folder by its path below it,
                               stored as it is, and read every entry back. With --against,
                               a name the archive holds is refused and nothing is written;
                               with --skip-held such files are left out and listed.
  3dtocgf pak add <pak> <file> <name> [--against <archive.p4k>]
  3dtocgf pak remove <pak> <name or folder/>
  3dtocgf pak list <pak> [--filter <text>] [--limit <n>]
                               Change or list a pack; it is checked after every change.
  3dtocgf archive list <archive> [--filter <text>] [--limit <n>]
  3dtocgf archive extract <archive> <name or folder/> <out>
                               List a pack or the game's archive (read only), or write one
                               entry, or every entry under a folder, out of it.
  3dtocgf xml <file>             Print a binary XML file (.mtl, .cdf, .chrparams) as text.
  3dtocgf texture <file.dds> <out.png>
                               Write a stored texture as a PNG picture, from its head file
                               and the numbered files beside it.
  3dtocgf mcp                    Serve these commands as Model Context Protocol tools over
                               standard input and output.
  3dtocgf                        With no arguments, open the window: convert, compare a model
                               with its source, and run any command from its Tools form.
  --key-from <path>            With any command that reads a .p4k archive: StarBreaker's
                               source folder (github.com/diogotr7/StarBreaker), or a file
                               holding the key of the archive's encrypted entries. The key is
                               not built into this program; it is read from there and checked.
  3dtocgf --version              Print the version.
  3dtocgf notices               Print the program's licence (NOTICE and LICENSE) and the
                               licences of what it is built from (THIRD_PARTY_NOTICES.txt).
  3dtocgf help                   Show this text.

Exit codes: 0 success, 1 a file failed, 2 wrong usage.";

/// The licence texts the program carries whole, so a copy of it needs nothing beside it:
/// `notices` prints them, and the release workflow checks that the executable holds each.
const NOTICES: [&str; 3] = [include_str!("../NOTICE"), include_str!("../LICENSE"), include_str!("../THIRD_PARTY_NOTICES.txt")];

fn convert(input: &str, out: &str, skeleton: Option<&str>, bones: Option<&str>, named: &Named) -> ExitCode {
    let height = match named.height.as_deref().map(str::parse::<f32>) {
        None => None,
        Some(Ok(metres)) if metres > 0.0 && metres.is_finite() => Some(metres),
        Some(_) => {
            eprintln!("3dtocgf: --height takes a number of metres, such as 2.18");
            return ExitCode::from(2);
        }
    };
    let options = report::ConvertOptions {
        skeleton: skeleton.map(Into::into),
        bones: bones.map(Into::into),
        collection: named.collection.clone(),
        texture_folder: named.texture_folder.clone(),
        height,
        layers: named.layers.clone().map(Into::into),
        materials: named.materials.as_deref().map(crate::tools::paths).unwrap_or_default(),
        body: named.body.clone().map(Into::into),
    };
    match report::convert(Path::new(input), Path::new(out), &options) {
        Ok(c) => {
            for file in &c.files {
                println!("wrote {}", file.display());
            }
            println!("{}", c.summary());
            for w in &c.warnings {
                eprintln!("warning: {w}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("3dtocgf: {e}");
            ExitCode::from(1)
        }
    }
}

/// The choices given by name, wherever they sit on the command line.
#[derive(Default)]
struct Named {
    collection: Option<String>,
    texture_folder: Option<String>,
    height: Option<String>,
    layers: Option<String>,
    materials: Option<String>,
    body: Option<String>,
    pendulum: Option<String>,
    proxies: Option<String>,
    scale: Option<String>,
    made_for: Option<String>,
    played_on: Option<String>,
    other_meshes: Option<String>,
    own_clips: Option<String>,
    rename: Option<String>,
    archive: Option<String>,
    against: Option<String>,
    prefix: Option<String>,
    params: Option<String>,
    character: Option<String>,
    character_name: Option<String>,
    filter: Option<String>,
    limit: Option<String>,
    source: Option<String>,
    key_from: Option<String>,
    standalone: Option<String>,
    attached: Option<String>,
    clip: Option<String>,
    frames: Option<String>,
}

fn export_glb(file: &str, out: &str, animation: Option<&Path>, collection: Option<&str>) -> ExitCode {
    match report::export_glb(Path::new(file), Path::new(out), animation, collection) {
        Ok(e) => {
            println!(
                "wrote {out}: {} bytes, {} vertices, {} triangles, {} bones, {} animation clips, bounds {:.4} m from the stored box",
                e.bytes, e.vertices, e.triangles, e.bones, e.clips, e.box_error
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("3dtocgf: {e}");
            ExitCode::from(1)
        }
    }
}

/// Run one command line (the arguments after the program's name) and say how it ended.
pub fn run(mut args: Vec<String>) -> ExitCode {
    // These choices may sit anywhere after the command.
    let mut named = Named::default();
    for (flag, slot) in [("--collection", &mut named.collection), ("--texture-folder", &mut named.texture_folder), ("--height", &mut named.height), ("--layers", &mut named.layers), ("--materials", &mut named.materials), ("--body", &mut named.body), ("--pendulum", &mut named.pendulum), ("--proxies", &mut named.proxies), ("--scale", &mut named.scale), ("--made-for", &mut named.made_for), ("--played-on", &mut named.played_on), ("--other-meshes", &mut named.other_meshes), ("--own-clips", &mut named.own_clips), ("--rename", &mut named.rename), ("--archive", &mut named.archive), ("--against", &mut named.against), ("--prefix", &mut named.prefix), ("--params", &mut named.params), ("--character", &mut named.character), ("--character-name", &mut named.character_name), ("--filter", &mut named.filter), ("--limit", &mut named.limit), ("--source", &mut named.source), ("--key-from", &mut named.key_from), ("--standalone", &mut named.standalone), ("--attached", &mut named.attached), ("--clip", &mut named.clip), ("--frames", &mut named.frames)] {
        if let Some(at) = args.iter().position(|a| a == flag) {
            if at + 1 >= args.len() {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
            *slot = Some(args.remove(at + 1));
            args.remove(at);
        }
    }
    // A flag that takes no value.
    let skip_held = match args.iter().position(|a| a == "--skip-held") {
        Some(at) => {
            args.remove(at);
            true
        }
        None => false,
    };
    // The key of a large archive's encrypted entries, from the user's copy of StarBreaker's
    // source or a file holding it; checked before any command runs.
    if let Some(path) = &named.key_from {
        if let Err(e) = crate::archive::use_key_from(Path::new(path)) {
            eprintln!("3dtocgf: {e}");
            return ExitCode::from(1);
        }
    }
    let collection = named.collection.as_deref();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["inspect", file] => inspect(Path::new(file)),
        ["round-trip", path] => round_trip(Path::new(path)),
        ["mcp"] => match crate::mcp::serve(std::io::stdin().lock(), std::io::stdout()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("3dtocgf: {e}");
                ExitCode::from(1)
            }
        },
        ["convert", input, out] => convert(input, out, None, None, &named),
        ["convert", input, out, "--skeleton", skeleton] => convert(input, out, Some(skeleton), None, &named),
        ["convert", input, out, "--skeleton", skeleton, "--bones", bones] => convert(input, out, Some(skeleton), Some(bones), &named),
        ["list", file] => match report::list_source(Path::new(file)) {
            Ok(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("3dtocgf: {e}");
                ExitCode::from(1)
            }
        },
        ["map-bones", input, skeleton, out] => match report::map_bones(Path::new(input), Path::new(skeleton), Path::new(out), collection) {
            Ok((mapped, bones, targets)) => {
                println!("wrote {out}: {mapped} of {bones} source bones mapped onto {targets} bones of the skeleton");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("3dtocgf: {e}");
                ExitCode::from(1)
            }
        },
        ["xml", file] => match std::fs::read(file).map_err(|e| e.to_string()).and_then(|d| crate::xmlb::parse(&d).map_err(|e| e.to_string())) {
            Ok(tree) => {
                print!("{}", crate::xmlb::to_text(&tree));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("3dtocgf: {file}: {e}");
                ExitCode::from(1)
            }
        },
        ["package", converted, stem, out, place, params, tail @ ..] if tail.is_empty() || tail.len() == 2 => {
            let animations = match tail {
                [folder, from] => Some((folder.into(), from.to_string())),
                _ => None,
            };
            let scale = match named.scale.as_deref().map(|s| tools::factor(s, "--scale")).transpose() {
                Ok(scale) => scale.unwrap_or(1.0),
                Err(e) => return usage_error(&e),
            };
            let archive = named.archive.clone().map(Into::into);
            let options = report::PackageOptions { converted: converted.into(), stem: stem.to_string(), out: out.into(), place: place.to_string(), params: params.into(), animations, scale, archive };
            finish(tools::package(&options))
        }
        ["reshape", source, target, mapping, out, name, skins @ ..] if !skins.is_empty() => {
            let skins: Vec<std::path::PathBuf> = skins.iter().map(Into::into).collect();
            finish(tools::reshape(Path::new(source), Path::new(target), Path::new(mapping), Path::new(out), name, &skins))
        }
        ["animation-folder", params, out, from, to] => finish(tools::animation_folder(Path::new(params), Path::new(out), from, to)),
        ["animation-database", params, out, path] => finish(tools::animation_database(Path::new(params), Path::new(out), path)),
        ["animation-image", original, out, data @ ..] if !data.is_empty() => {
            let folders: Vec<std::path::PathBuf> = data.iter().map(std::path::PathBuf::from).collect();
            finish(tools::animation_image(Path::new(original), Path::new(out), &folders))
        }
        ["look", skin, animation, out] => finish(tools::look(Path::new(skin), Path::new(animation), Path::new(out), named.clip.as_deref(), named.frames.as_deref(), named.own_clips.as_deref().map(Path::new), named.played_on.as_deref().map(Path::new))),
        ["check-skeleton", skeleton, out, skins @ ..] if !skins.is_empty() => {
            let skins: Vec<std::path::PathBuf> = skins.iter().map(std::path::PathBuf::from).collect();
            finish(tools::check_skeleton(Path::new(skeleton), Path::new(out), &skins, named.own_clips.as_deref().map(Path::new)))
        }
        ["material-from", mesh, out, sources @ ..] if !sources.is_empty() => {
            let sources: Vec<std::path::PathBuf> = sources.iter().map(std::path::PathBuf::from).collect();
            finish(tools::material_from(Path::new(mesh), Path::new(out), &sources))
        }
        ["see-through", skins @ ..] if !skins.is_empty() => {
            let skins: Vec<std::path::PathBuf> = skins.iter().map(std::path::PathBuf::from).collect();
            finish(tools::see_through(&skins))
        }
        ["rig", model, plan, out] => finish(tools::rig(Path::new(model), Path::new(plan), Path::new(out))),
        ["helpers", model] => finish(tools::helpers(Path::new(model), None, None)),
        ["helpers", model, list, out] => finish(tools::helpers(Path::new(model), Some(Path::new(list)), Some(Path::new(out)))),
        ["parts", skin] => finish(tools::parts_list(Path::new(skin))),
        ["parts", skin, plan, out] => finish(tools::parts(Path::new(skin), Path::new(plan), Path::new(out))),
        ["author", skin, script, out] => {
            let (Some(made_for), Some(own_clips)) = (named.made_for.as_deref(), named.own_clips.as_deref()) else {
                return usage_error("author needs --made-for <skeleton.chr> and --own-clips <folder>");
            };
            finish(tools::author(Path::new(skin), Path::new(script), Path::new(out), Path::new(made_for), Path::new(own_clips), named.played_on.as_deref().map(Path::new), named.other_meshes.as_deref().map(Path::new), named.standalone.as_deref().map(Path::new), named.attached.as_deref().map(Path::new)))
        }
        ["fit-clips", skin, animation, out] => {
            let scale = match named.scale.as_deref().map(|s| tools::factor(s, "--scale")).transpose() {
                Ok(scale) => scale,
                Err(e) => return usage_error(&e),
            };
            let options = tools::FitOptions {
                scale,
                rename: named.rename.as_deref().and_then(|r| r.split_once('=')),
                made_for: named.made_for.as_deref().map(Path::new),
                played_on: named.played_on.as_deref().map(Path::new),
                other_meshes: named.other_meshes.as_deref().map(Path::new),
                own_clips: named.own_clips.as_deref().map(Path::new),
            };
            finish(tools::fit_clips(Path::new(skin), Path::new(animation), Path::new(out), &options))
        }
        ["texture", file, out] => finish(tools::texture(Path::new(file), Path::new(out))),
        ["own-skeleton", source, skeleton, name, out] => finish(crate::pack::own_skeleton(&crate::pack::OwnSkeleton {
            source: Path::new(source),
            skeleton,
            name,
            out: Path::new(out),
            params: named.params.as_deref().map(Path::new),
            character: named.character.as_deref(),
            character_name: named.character_name.as_deref(),
        })),
        ["character-definition", out, path, skeleton, skins @ ..] if !skins.is_empty() => {
            let skins: Vec<String> = skins.iter().map(|s| s.to_string()).collect();
            let proxies: Vec<String> = named.proxies.as_deref().map(|p| p.split([';', ',']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()).unwrap_or_default();
            let pendulums: Vec<String> = named.pendulum.as_deref().map(|p| p.split([';', ',']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()).unwrap_or_default();
            finish(crate::pack::character_definition(&crate::pack::CharacterDefinition { out: Path::new(out), path, skeleton, skins: &skins, source: named.source.as_deref().map(Path::new), pendulums: &pendulums, proxies: &proxies }))
        }
        ["collisions", folder, against] => finish(crate::pack::collisions(Path::new(folder), Path::new(against))),
        ["pak", "build", folder, out] => finish(crate::pack::build(Path::new(folder), Path::new(out), named.prefix.as_deref(), named.against.as_deref().map(Path::new), skip_held)),
        ["pak", "add", pack, file, name] => finish(crate::pack::add(Path::new(pack), Path::new(file), name, named.against.as_deref().map(Path::new))),
        ["pak", "remove", pack, name] => finish(crate::pack::remove(Path::new(pack), name)),
        ["pak", "list", archive] | ["archive", "list", archive] => {
            let limit = match named.limit.as_deref().map(str::parse::<usize>) {
                None => 500,
                Some(Ok(n)) => n,
                Some(Err(_)) => return usage_error("--limit takes a whole number, such as 200"),
            };
            finish(crate::pack::list(Path::new(archive), named.filter.as_deref(), limit))
        }
        ["archive", "extract", archive, name, out] => finish(crate::pack::extract(Path::new(archive), name, Path::new(out))),
        ["export-glb", file, out] => export_glb(file, out, None, collection),
        ["export-glb", file, out, animation] => export_glb(file, out, Some(Path::new(animation)), collection),
        ["version"] | ["--version"] | ["-V"] => {
            println!("3dtocgf {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["help"] | ["--help"] | ["-h"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        ["notices"] => {
            for text in NOTICES {
                println!("{text}");
            }
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn inspect(path: &Path) -> ExitCode {
    let mut paths = vec![path.to_path_buf()];
    let mut companion = path.as_os_str().to_owned();
    companion.push("m");
    let companion = Path::new(&companion);
    let has_companion = matches!(
        path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(),
        Some("cgf" | "cga" | "skin")
    );
    if has_companion && companion.is_file() {
        paths.push(companion.to_path_buf());
    }
    let mut code = ExitCode::SUCCESS;
    for p in paths {
        match report::inspect(&p) {
            Ok(text) => {
                if text.contains("cannot read") {
                    code = ExitCode::from(1);
                }
                print!("{text}");
            }
            Err(e) => {
                eprintln!("3dtocgf: cannot open {}: {e}", p.display());
                code = ExitCode::from(1);
            }
        }
    }
    code
}

fn round_trip(path: &Path) -> ExitCode {
    match report::round_trip(path) {
        Ok(result) => {
            for line in result.failures.iter().take(20) {
                eprintln!("{line}");
            }
            if result.failures.len() > 20 {
                eprintln!("... and {} more", result.failures.len() - 20);
            }
            for line in result.notes.iter().take(25) {
                eprintln!("note: {line}");
            }
            if result.notes.len() > 25 {
                eprintln!("... and {} more notes", result.notes.len() - 25);
            }
            print!("{}", result.summary());
            if result.passed() { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        Err(e) => {
            eprintln!("3dtocgf: cannot read {}: {e}", path.display());
            ExitCode::from(1)
        }
    }
}

/// Print a command's report, or its failure.
fn finish(result: Result<String, String>) -> ExitCode {
    match result {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("3dtocgf: {e}");
            ExitCode::from(1)
        }
    }
}

fn usage_error(message: &str) -> ExitCode {
    eprintln!("3dtocgf: {message}");
    ExitCode::from(2)
}
