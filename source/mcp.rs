//! A Model Context Protocol server over standard input and output.
//!
//! One JSON-RPC message per line in, one per line out. Nothing here opens a network
//! connection; the tools read and write only the paths they are given.

use std::io::{self, BufRead, Write};
use std::path::Path;

use crate::json::{self, Value};
use crate::report;
use crate::tools;

const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// One argument: its name, its kind, and what it is. All arguments are text; the kind says
/// what the text names, for a form to offer the right chooser:
/// `file:<extensions>` a file to read, `save:<extension>` a file to write, `folder`,
/// `path` (a file or a folder), `folders` or `files:<extensions>` (several, separated by ';'),
/// and `text`.
pub type Field = (&'static str, &'static str, &'static str);

/// The key of a large archive's encrypted entries, for every tool that reads entries from one.
const KEY_FROM: Field = (
    "key_from",
    "path",
    "StarBreaker's source folder (github.com/diogotr7/StarBreaker), or a file holding the key of a .p4k archive's encrypted entries. The key is not built into this program; it is read from there, checked, and kept until the program ends. Needed only when an encrypted entry is read.",
);

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    /// Required arguments.
    pub arguments: &'static [Field],
    /// Arguments that may be left out.
    pub optional: &'static [Field],
}

/// Every tool, in the order a form lists them.
pub const TOOLS: [Tool; 23] = [
    Tool {
        name: "fit_clips",
        description: "Write copies of animation databases fitted to a skinned mesh: where a foot would pass below the ground the ankle is raised and the knee bends to carry it. With made_for the clips are carried onto the mesh's own skeleton first; with own_clips its helper bones are keyed by rules learned from its own clips.",
        arguments: &[
            ("mesh", "file:skin", "The skinned mesh (.skin)."),
            ("animation", "path", "An animation database (.dba), or a folder of them."),
            ("output_folder", "folder", "The folder to write the fitted databases into."),
        ],
        optional: &[
            ("scale", "text", "A factor the places bones move to are multiplied by, for a mesh on an enlarged skeleton, such as 1.139."),
            ("rename", "text", "from=to: clip paths that start with from start with to instead."),
            ("made_for", "file:chr", "The skeleton the clips were made for, when it is not the mesh's."),
            ("played_on", "file:chr", "The mesh's own full skeleton, when the mesh file holds only the bones it is bound to."),
            ("other_meshes", "folder", "A folder of the character's other meshes, whose bones are kept too."),
            ("own_clips", "path", "The mesh skeleton's own clips (databases or single-clip files), to learn its helper bones from."),
        ],
    },
    Tool {
        name: "author",
        description: "Make clips from a script of key poses (where the hips, hands and feet are on which frames, how the spine and head bend, which way a held shaft points) for a skinned mesh, and write them as an animation database, with each key pose as a clip in <name>_keys.dba beside it. The clips are named under a folder named after the database file.",
        arguments: &[
            ("mesh", "file:skin", "The skinned mesh (.skin)."),
            ("script", "file:txt", "The script of key poses."),
            ("output", "save:dba", "The animation database to write."),
            ("made_for", "file:chr", "The skeleton whose joints the script keys (the one human clips are made for)."),
            ("own_clips", "path", "The mesh skeleton's own clips, to borrow poses from and learn its helper bones from."),
        ],
        optional: &[
            ("played_on", "file:chr", "The mesh's own full skeleton, when the mesh file holds only the bones it is bound to."),
            ("other_meshes", "folder", "A folder of the character's other meshes, whose bones are kept too."),
        ],
    },
    Tool {
        name: "package",
        description: "Lay converted files out ready to use under a root folder: the mesh, material and textures under a place with texture paths in full, and a character definition (.cdf). With an enlarged set, also its skeleton's parameters file and the given animations fitted to the feet. With an archive, also Animations/Animations.img with a record for every clip of the package.",
        arguments: &[
            ("converted_folder", "folder", "The folder convert wrote."),
            ("name", "text", "The name the converted files start with."),
            ("output_folder", "folder", "The root folder to lay the files out under (the data folder)."),
            ("place", "text", "Where the mesh goes, such as Objects/Characters/hero."),
            ("params", "file:chrparams", "The parameters file (.chrparams) of the skeleton the mesh was moved onto."),
        ],
        optional: &[
            ("animation_folder", "folder", "Animation databases made for that skeleton, to fit to the mesh."),
            ("animation_path", "text", "The path those databases have where they are used, such as Animations/Characters/Human/male. Needed with animation_folder."),
            ("scale", "text", "The factor the enlarged files were made with, such as 1.139."),
            ("archive", "file:p4k,img", "A .p4k archive (read only) or an Animations.img to start the animation header image from."),
            KEY_FROM,
        ],
    },
    Tool {
        name: "reshape",
        description: "Move a skeleton's bones to where a mesh's own skeleton has them, so clips made for the first play on meshes made for the second, and write the reshaped skeleton and meshes.",
        arguments: &[
            ("mesh_skeleton", "file:chr", "The skeleton the meshes were made for."),
            ("animated_skeleton", "file:chr", "The skeleton the clips were made for."),
            ("mapping", "file:txt", "The bone mapping file."),
            ("output_folder", "folder", "The folder to write into."),
            ("name", "text", "The name the written files start with."),
            ("meshes", "files:skin", "The skinned meshes to carry over, separated by ';'."),
        ],
        optional: &[],
    },
    Tool {
        name: "animation_folder",
        description: "Write a copy of a skeleton parameters file (.chrparams) whose animation paths that start with one folder start with another instead.",
        arguments: &[
            ("params", "file:chrparams", "The skeleton parameters file."),
            ("output", "save:chrparams", "The parameters file to write."),
            ("from", "text", "The folder the paths start with now."),
            ("to", "text", "The folder they should start with."),
        ],
        optional: &[],
    },
    Tool {
        name: "animation_image",
        description: "Write a copy of the animation header image (Animations/Animations.img) with a record for every clip of every animation database (.dba) under the data folders, so the engine gives those clips ids. The original's records stay as they are; the result is read back and checked before it is written.",
        arguments: &[
            ("original", "file:p4k,img", "The original Animations.img, or a .p4k archive to read it from (read only)."),
            ("output", "save:img", "The image file to write, normally <data folder>/Animations/Animations.img."),
            ("data_folders", "folders", "The data folders whose databases get records, separated by ';' or new lines. Give every package that will be installed together."),
        ],
        optional: &[KEY_FROM],
    },
    Tool {
        name: "animation_database",
        description: "Write a copy of a skeleton parameters file (.chrparams) whose animation list also loads the animation databases at a path.",
        arguments: &[
            ("params", "file:chrparams", "The skeleton parameters file."),
            ("output", "save:chrparams", "The parameters file to write."),
            ("path", "text", "A database, or a pattern such as Animations/Characters/<name>/*/*.dba, as it is used in the game's data."),
        ],
        optional: &[],
    },
    Tool {
        name: "own_skeleton",
        description: "Give a stock character a skeleton of its own name, so a changed parameters file (.chrparams) can be added beside the game's data instead of replacing the stock one, which a mounted pack cannot do. Writes <name>.chr (the stock skeleton byte for byte) and <name>.chrparams beside it, and with character a copy of that character definition (.cdf) on the new skeleton. Refuses any name the game's data already holds; the game's archive is only read.",
        arguments: &[
            ("source", "path", "The game's data: its large archive (.p4k, read only) or a data folder."),
            ("skeleton", "text", "The stock skeleton's path in the data, such as Objects/Characters/x/x_skeleton.chr."),
            ("name", "text", "The new skeleton's file name without .chr, such as x_skeleton_mx."),
            ("output_folder", "folder", "The data folder to write into, laid out as the game's data is."),
        ],
        optional: &[
            ("params", "file:chrparams", "The parameters file the new skeleton uses, such as one animation_database wrote; without it the stock skeleton's own is copied."),
            ("character", "text", "A stock character definition's path in the data (.cdf) to copy onto the new skeleton."),
            ("character_name", "text", "The copied definition's file name without .cdf; without it, the stock name with the new skeleton's ending, such as x_mx."),
            KEY_FROM,
        ],
    },
    Tool {
        name: "character_definition",
        description: "Write a character definition (.cdf) from scratch: a skeleton and the skinned meshes attached to it, each with its material (given after '=', or the .mtl of the mesh's name beside it). With source, every file named must exist in the game's data or the output folder, and the definition's own name must be new.",
        arguments: &[
            ("output_folder", "folder", "The data folder to write into, laid out as the game's data is."),
            ("path", "text", "The definition's path in the data, such as Objects/Characters/x/x_mx.cdf."),
            ("skeleton", "text", "The skeleton's path in the data, such as one own_skeleton wrote."),
            ("skins", "text", "The skinned meshes' paths in the data, separated by ';' or new lines, each optionally mesh=material."),
        ],
        optional: &[("source", "path", "The game's data: its large archive (.p4k, read only) or a data folder, to check the names against."), KEY_FROM],
    },
    Tool {
        name: "collisions",
        description: "List the files of a data folder whose names the game's archive already holds, and whether its copy is the same. A mounted pack can only add files, so such a file would be ignored.",
        arguments: &[
            ("folder", "folder", "The data folder, laid out as the game's data is."),
            ("against", "file:p4k,pak", "The game's large archive (.p4k, read only)."),
        ],
        optional: &[KEY_FROM],
    },
    Tool {
        name: "pak_build",
        description: "Write a pack (.pak, an ordinary ZIP that stores each file as it is) of every file under a data folder, named by their paths below it, then read every entry back and check it. With against, a name the game's archive already holds is refused and nothing is written.",
        arguments: &[
            ("folder", "folder", "The data folder to pack, laid out as the game's data is."),
            ("output", "save:pak", "The pack to write."),
        ],
        optional: &[
            ("prefix", "text", "A folder written before every name, such as Data, as the engine's mount point needs."),
            ("against", "file:p4k", "The game's large archive (read only), to refuse names it already holds."),
            ("skip_held", "text", "yes: leave the files whose names the archive holds out of the pack and list them, instead of refusing."),
            KEY_FROM,
        ],
    },
    Tool {
        name: "pak_add",
        description: "Put a file into a pack under a name, replacing an entry of that name, and check the pack after. Makes the pack when it does not exist.",
        arguments: &[
            ("pack", "save:pak", "The pack."),
            ("file", "file:*", "The file to put in."),
            ("name", "text", "Its name in the pack, such as Data/Objects/Characters/x/x.cdf."),
        ],
        optional: &[("against", "file:p4k", "The game's large archive (read only), to refuse a name it already holds."), KEY_FROM],
    },
    Tool {
        name: "pak_remove",
        description: "Take an entry out of a pack, or every entry under a folder name that ends in /, and check the pack after.",
        arguments: &[("pack", "file:pak", "The pack."), ("name", "text", "The entry's name, or a folder name ending in /.")],
        optional: &[],
    },
    Tool {
        name: "archive_list",
        description: "List the entries of a pack or of the game's large archive (read only), with their sizes; names are compared without case and with or without a leading Data/.",
        arguments: &[("archive", "file:p4k,pak,zip", "The archive or pack.")],
        optional: &[
            ("filter", "text", "Only names that contain this, such as objects/characters/x/."),
            ("limit", "text", "At most this many lines; 500 when left out."),
        ],
    },
    Tool {
        name: "archive_extract",
        description: "Write one entry of a pack or of the game's large archive (read only) to a file, or every entry under a folder name ending in / into a folder, keeping their paths below it.",
        arguments: &[
            ("archive", "file:p4k,pak,zip", "The archive or pack."),
            ("name", "text", "The entry's name, or a folder name ending in /."),
            ("output", "path", "The file to write, or for a folder name the folder to write into."),
        ],
        optional: &[KEY_FROM],
    },
    Tool {
        name: "texture",
        description: "Write a stored texture (.dds, with the numbered files beside it) as a PNG picture.",
        arguments: &[("path", "file:dds", "The texture's head file (.dds)."), ("output", "save:png", "The PNG file to write.")],
        optional: &[],
    },
    Tool {
        name: "inspect",
        description: "Print the structure of an #ivo container file (.cgf, .cgfm, .cga, .skin, .skinm, .chr, .dba): its chunks, and the decoded contents of the ones this program understands.",
        arguments: &[("path", "file:cgf,cgfm,cga,cgam,skin,skinm,chr,dba,caf", "The file to inspect.")],
        optional: &[],
    },
    Tool {
        name: "round_trip",
        description: "Read every mesh and binary XML file under a folder (or one file), write each back, and report how many come back byte for byte, with consistency checks on the decoded contents.",
        arguments: &[("path", "path", "The folder or file to check.")],
        optional: &[],
    },
    Tool {
        name: "list",
        description: "List the collections a .blend file holds, with how many objects each has. The file is read directly; no other program is needed.",
        arguments: &[("path", "file:blend", "The .blend file.")],
        optional: &[],
    },
    Tool {
        name: "convert",
        description: "Convert a Wavefront OBJ, binary glTF (.glb) or .blend model into a static mesh (.cgf, .cgfm), or a skinned mesh (.skin, .skinm) when it has a skin, with its material file (.mtl) and textures, then read the result back and report how it compares with the source.",
        arguments: &[("input", "file:obj,glb,blend", "The .obj, .glb or .blend file to convert."), ("output_folder", "folder", "The folder to write the converted files into.")],
        optional: &[
            ("skeleton", "file:chr", "A skeleton file (.chr) to move a skinned model onto."),
            ("bones", "file:txt", "A bone mapping file for that move, as map_bones writes; without one the mapping is guessed from names."),
            ("collection", "text", "The collection to take from a .blend file, as the list tool names it."),
            ("texture_folder", "text", "The folder the textures will sit in where the files are used, written before each texture's name in the material file."),
            ("layers", "folder", "A folder that holds a layer library (layer files under materials/layers); each textured material then becomes a layered material built from those layers."),
            ("height", "text", "How tall the model should stand, in metres, as text such as 2.18. A static mesh is scaled to it; for a mesh moved onto a skeleton the scale factor is reported and a second set of files is written at that height on an enlarged copy of the skeleton."),
        ],
    },
    Tool {
        name: "map_bones",
        description: "Guess which bone of a skeleton takes over for each bone of a skinned model, and write the guess as a mapping file (one `source bone = target bone` per line) to check and correct before converting.",
        arguments: &[
            ("input", "file:glb,blend", "The skinned .glb or .blend model."),
            ("skeleton", "file:chr", "The skeleton file (.chr) to map onto."),
            ("output", "save:txt", "The mapping file to write."),
        ],
        optional: &[("collection", "text", "The collection to take from a .blend file, as the list tool names it.")],
    },
    Tool {
        name: "export_glb",
        description: "Write a mesh as a binary glTF file for viewing, with bones and weights when it has them. A skeleton file (.chr) is written as a stick figure.",
        arguments: &[
            ("path", "file:cgf,cga,skin,chr,blend", "Either file of the mesh pair, for example the .cgf or the .skin, or a .chr skeleton, or a .blend file."),
            ("output", "save:glb", "The .glb file to write."),
        ],
        optional: &[
            ("animation", "file:dba", "An animation database (.dba) whose clips are added for the bones the model has."),
            ("collection", "text", "The collection to take from a .blend file, as the list tool names it."),
        ],
    },
    Tool {
        name: "xml",
        description: "Print a binary XML file (.mtl, .cdf, .chrparams) as XML text.",
        arguments: &[("path", "file:mtl,cdf,chrparams,xml", "The binary XML file.")],
        optional: &[],
    },
];

fn tool_list(with_window: bool) -> Value {
    let window: &[Tool] = if with_window { &WINDOW_TOOLS } else { &[] };
    let tools = TOOLS
        .iter()
        .chain(window)
        .map(|tool| {
            let properties = tool
                .arguments
                .iter()
                .chain(tool.optional)
                .map(|(name, _, what)| (*name, Value::object(vec![("type", Value::text("string")), ("description", Value::text(*what))])))
                .collect();
            let required = tool.arguments.iter().map(|(name, _, _)| Value::text(*name)).collect();
            Value::object(vec![
                ("name", Value::text(tool.name)),
                ("description", Value::text(tool.description)),
                (
                    "inputSchema",
                    Value::object(vec![
                        ("type", Value::text("object")),
                        ("properties", Value::object(properties)),
                        ("required", Value::List(required)),
                    ]),
                ),
            ])
        })
        .collect();
    Value::object(vec![("tools", Value::List(tools))])
}

/// Run one tool with text arguments given by name, as a form gives them. Empty values count
/// as left out.
pub fn call(name: &str, arguments: &[(String, String)]) -> Result<String, String> {
    run_tool(name, &Value::object(arguments.iter().map(|(k, v)| (k.as_str(), Value::text(v.as_str()))).collect()))
}

/// Run one tool. `Err` holds the message for a failed call.
fn run_tool(name: &str, arguments: &Value) -> Result<String, String> {
    let tool = TOOLS.iter().find(|t| t.name == name).ok_or_else(|| format!("no tool is named {name:?}"))?;
    let mut values = Vec::new();
    for (argument, _, _) in tool.arguments {
        let value = arguments
            .get(argument)
            .and_then(Value::as_str)
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| format!("{name} needs the text argument {argument:?}"))?;
        values.push(Path::new(value.trim()));
    }
    let io_error = |e: io::Error| e.to_string();
    let text = |key: &str| arguments.get(key).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
    let optional_path = |key: &str| text(key).map(Path::new);
    if let Some(path) = text("key_from") {
        crate::archive::use_key_from(Path::new(path))?;
    }
    let words = |i: usize| values[i].to_string_lossy().into_owned();
    let collection = text("collection");
    match name {
        "fit_clips" => {
            let scale = text("scale").map(|s| tools::factor(s, "scale")).transpose()?;
            let rename = match text("rename") {
                None => None,
                Some(r) => Some(r.split_once('=').ok_or("rename takes from=to")?),
            };
            let options = tools::FitOptions { scale, rename, made_for: optional_path("made_for"), played_on: optional_path("played_on"), other_meshes: optional_path("other_meshes"), own_clips: optional_path("own_clips") };
            tools::fit_clips(values[0], values[1], values[2], &options)
        }
        "author" => tools::author(values[0], values[1], values[2], values[3], values[4], optional_path("played_on"), optional_path("other_meshes")),
        "package" => {
            let animations = match (text("animation_folder"), text("animation_path")) {
                (Some(folder), Some(path)) => Some((folder.into(), path.to_string())),
                (None, None) => None,
                _ => return Err("package takes animation_folder and animation_path together".into()),
            };
            let scale = text("scale").map(|s| tools::factor(s, "scale")).transpose()?.unwrap_or(1.0);
            tools::package(&report::PackageOptions {
                converted: values[0].into(),
                stem: words(1),
                out: values[2].into(),
                place: words(3),
                params: values[4].into(),
                animations,
                scale,
                archive: text("archive").map(Into::into),
            })
        }
        "reshape" => {
            let meshes = tools::paths(&words(5));
            if meshes.is_empty() {
                return Err("reshape needs at least one mesh".into());
            }
            tools::reshape(values[0], values[1], values[2], values[3], &words(4), &meshes)
        }
        "animation_folder" => tools::animation_folder(values[0], values[1], &words(2), &words(3)),
        "animation_image" => tools::animation_image(values[0], values[1], &tools::paths(&words(2))),
        "animation_database" => tools::animation_database(values[0], values[1], &words(2)),
        "own_skeleton" => crate::pack::own_skeleton(&crate::pack::OwnSkeleton {
            source: values[0],
            skeleton: text("skeleton").unwrap_or_default(),
            name: text("name").unwrap_or_default(),
            out: values[3],
            params: optional_path("params"),
            character: text("character"),
            character_name: text("character_name"),
        }),
        "character_definition" => {
            let skins: Vec<String> = words(3).split([';', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
            crate::pack::character_definition(&crate::pack::CharacterDefinition {
                out: values[0],
                path: text("path").unwrap_or_default(),
                skeleton: text("skeleton").unwrap_or_default(),
                skins: &skins,
                source: optional_path("source"),
            })
        }
        "collisions" => crate::pack::collisions(values[0], values[1]),
        "pak_build" => crate::pack::build(values[0], values[1], text("prefix"), optional_path("against"), text("skip_held").is_some_and(|v| v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true"))),
        "pak_add" => crate::pack::add(values[0], values[1], text("name").unwrap_or_default(), optional_path("against")),
        "pak_remove" => crate::pack::remove(values[0], text("name").unwrap_or_default()),
        "archive_list" => {
            let limit = match text("limit") {
                None => 500,
                Some(l) => l.parse().map_err(|_| "limit takes a whole number, such as 200".to_string())?,
            };
            crate::pack::list(values[0], text("filter"), limit)
        }
        "archive_extract" => crate::pack::extract(values[0], text("name").unwrap_or_default(), values[2]),
        "texture" => tools::texture(values[0], values[1]),
        "list" => report::list_source(values[0]).map_err(io_error),
        "inspect" => report::inspect(values[0]).map_err(io_error),
        "round_trip" => {
            let result = report::round_trip(values[0]).map_err(io_error)?;
            let mut text = result.summary();
            for line in result.failures.iter().take(20) {
                text.push_str(&format!("failure: {line}\n"));
            }
            for line in result.notes.iter().take(20) {
                text.push_str(&format!("note: {line}\n"));
            }
            Ok(text)
        }
        "convert" => {
            let path = |name: &str| arguments.get(name).and_then(Value::as_str).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
            let options = report::ConvertOptions { skeleton: path("skeleton"), bones: path("bones"),
                collection: collection.map(String::from),
                layers: path("layers"),
                texture_folder: arguments.get("texture_folder").and_then(Value::as_str).filter(|v| !v.is_empty()).map(String::from),
                height: match arguments.get("height") {
                    None => None,
                    Some(value) => Some(
                        value
                            .as_f64()
                            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
                            .filter(|metres| *metres > 0.0 && metres.is_finite())
                            .ok_or_else(|| "height takes a number of metres, such as 2.18".to_string())? as f32,
                    ),
                },
            };
            let c = report::convert(values[0], values[1], &options).map_err(io_error)?;
            let mut text = String::new();
            for file in &c.files {
                text.push_str(&format!("wrote {}\n", file.display()));
            }
            text.push_str(&format!("{}\n", c.summary()));
            for warning in &c.warnings {
                text.push_str(&format!("warning: {warning}\n"));
            }
            Ok(text)
        }
        "map_bones" => {
            let (mapped, bones, targets) = report::map_bones(values[0], values[1], values[2], collection).map_err(io_error)?;
            Ok(format!("wrote {}: {mapped} of {bones} source bones mapped onto {targets} bones of the skeleton\n", values[2].display()))
        }
        "export_glb" => {
            let animation = arguments.get("animation").and_then(Value::as_str).filter(|v| !v.is_empty()).map(Path::new);
            let e = report::export_glb(values[0], values[1], animation, collection).map_err(io_error)?;
            Ok(format!(
                "wrote {}: {} bytes, {} vertices, {} triangles, {} bones, {} animation clips, bounds {:.4} m from the stored box\n",
                values[1].display(),
                e.bytes,
                e.vertices,
                e.triangles,
                e.bones,
                e.clips,
                e.box_error
            ))
        }
        "xml" => {
            let data = std::fs::read(values[0]).map_err(io_error)?;
            let tree = crate::xmlb::parse(&data).map_err(|e| e.to_string())?;
            Ok(crate::xmlb::to_text(&tree))
        }
        _ => Err(format!("no tool is named {name:?}")),
    }
}

fn error(id: Value, code: i32, message: &str) -> Value {
    Value::object(vec![
        ("jsonrpc", Value::text("2.0")),
        ("id", id),
        ("error", Value::object(vec![("code", Value::Number(code as f64)), ("message", Value::text(message))])),
    ])
}

/// One part of a tool's answer.
pub enum Content {
    Text(String),
    /// A PNG picture.
    Image(Vec<u8>),
}

/// A window the server can drive while a person watches it: its tools are listed and run
/// beside the command tools.
pub trait Window: Sync {
    fn call(&self, name: &str, arguments: &Value) -> Result<Vec<Content>, String>;
}

/// The tools that drive the open window, in the order they are listed.
pub const WINDOW_TOOLS: [Tool; 6] = [
    Tool {
        name: "ui_state",
        description: "Describe what the window shows now: the bar's buttons and whether each can be pressed, the open form with every field's name, label, value and choices, its buttons and what it still needs, the last report, the status line, how long a run has taken, warnings, and the models on each side.",
        arguments: &[],
        optional: &[],
    },
    Tool {
        name: "ui_click",
        description: "Press a button of the window by its label, as a person would, and describe the window after. A button that opens a file or folder chooser takes the path from `answer` instead of showing the system's dialog, so every step can be driven.",
        arguments: &[("label", "text", "The button's label, such as Tools, Run, Convert, Open source, Choose. The trailing … may be left out; case is ignored.")],
        optional: &[
            ("field", "text", "The field whose row holds the button, for buttons that several rows have (Choose…, File…, Folder…, Add…)."),
            ("answer", "path", "The file or folder to give the chooser the button opens, in place of the system's dialog."),
            ("wait", "text", "yes: wait until the work the button starts has finished before answering."),
        ],
    },
    Tool {
        name: "ui_set",
        description: "Type a value into a field of the window, or pick an entry of a list (the Command list of the Tools form, a .blend file's Collection, the Animation clip), and describe the window after.",
        arguments: &[
            ("field", "text", "The field's name or its label, as ui_state lists them."),
            ("value", "text", "The text to put in, or the entry to pick (its value or its words)."),
        ],
        optional: &[],
    },
    Tool {
        name: "ui_key",
        description: "Press a key in the window, as a person would, and describe the window after. Escape closes the form or list below the bar, the top one first, unless a run is going.",
        arguments: &[("key", "text", "The key's name, such as Escape.")],
        optional: &[],
    },
    Tool {
        name: "ui_wait",
        description: "Wait until the window has finished its current work, then describe it.",
        arguments: &[],
        optional: &[("seconds", "text", "How long to wait at most; 600 when left out.")],
    },
    Tool {
        name: "ui_screenshot",
        description: "A picture of the window as it is on screen, to see what the person watching sees.",
        arguments: &[],
        optional: &[("output", "save:png", "A PNG file to save the picture to as well.")],
    },
];

fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= chunk.len() { A[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

/// Answer one message. `None` for a notification, which gets no answer.
pub fn handle(message: &Value) -> Option<Value> {
    handle_with(message, None)
}

/// Answer one message, with the window's tools as well when a window is given.
pub fn handle_with(message: &Value, window: Option<&dyn Window>) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str);
    let Some(method) = method else {
        // An answer to something we never asked, or a malformed request.
        return id.map(|id| error(id, -32600, "the message has no method"));
    };
    let id = id?;
    let params = message.get("params").cloned().unwrap_or(Value::Object(Vec::new()));
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(VERSIONS[0]);
            Value::object(vec![
                ("protocolVersion", Value::text(version)),
                ("capabilities", Value::object(vec![("tools", Value::Object(Vec::new()))])),
                (
                    "serverInfo",
                    Value::object(vec![("name", Value::text("3dtocgf")), ("version", Value::text(env!("CARGO_PKG_VERSION")))]),
                ),
            ])
        }
        "ping" => Value::Object(Vec::new()),
        "tools/list" => tool_list(window.is_some()),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let arguments = params.get("arguments").cloned().unwrap_or(Value::Object(Vec::new()));
            let answer = match window {
                Some(w) if WINDOW_TOOLS.iter().any(|t| t.name == name) => w.call(name, &arguments),
                _ => run_tool(name, &arguments).map(|text| vec![Content::Text(text)]),
            };
            let (content, failed) = match answer {
                Ok(parts) => (parts, false),
                Err(message) => (vec![Content::Text(message)], true),
            };
            let content = content
                .into_iter()
                .map(|c| match c {
                    Content::Text(text) => Value::object(vec![("type", Value::text("text")), ("text", Value::text(text))]),
                    Content::Image(png) => Value::object(vec![("type", Value::text("image")), ("data", Value::text(base64(&png))), ("mimeType", Value::text("image/png"))]),
                })
                .collect();
            Value::object(vec![("content", Value::List(content)), ("isError", Value::Bool(failed))])
        }
        _ => return Some(error(id, -32601, &format!("unknown method {method:?}"))),
    };
    Some(Value::object(vec![("jsonrpc", Value::text("2.0")), ("id", id), ("result", result)]))
}

/// Serve until the input ends.
pub fn serve(input: impl BufRead, output: impl Write) -> io::Result<()> {
    serve_with(input, output, None)
}

/// Serve until the input ends, with the window's tools as well when a window is given.
pub fn serve_with(input: impl BufRead, mut output: impl Write, window: Option<&dyn Window>) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        // Some shells (Windows PowerShell 5.1) start piped text with a byte order mark.
        let line = line.trim_start_matches('\u{feff}');
        if line.trim().is_empty() {
            continue;
        }
        let answer = match json::parse(&line) {
            Ok(message) => handle_with(&message, window),
            Err(e) => Some(error(Value::Null, -32700, &format!("not JSON: {e}"))),
        };
        if let Some(answer) = answer {
            writeln!(output, "{}", answer.write())?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(text: &str) -> Option<Value> {
        handle(&json::parse(text).unwrap())
    }

    #[test]
    fn initialize_echoes_a_known_version() {
        let answer = ask(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#).unwrap();
        let result = answer.get("result").unwrap();
        assert_eq!(result.get("protocolVersion").unwrap().as_str(), Some("2024-11-05"));
        assert_eq!(result.get("serverInfo").unwrap().get("name").unwrap().as_str(), Some("3dtocgf"));
        let answer = ask(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#).unwrap();
        assert_eq!(answer.get("result").unwrap().get("protocolVersion").unwrap().as_str(), Some(VERSIONS[0]));
    }

    #[test]
    fn notifications_get_no_answer() {
        assert!(ask(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    }

    #[test]
    fn tools_are_listed_with_their_arguments() {
        let answer = ask(r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#).unwrap();
        assert_eq!(answer.get("id").unwrap().as_str(), Some("a"));
        let tools = answer.get("result").unwrap().get("tools").unwrap().as_list().unwrap();
        assert_eq!(tools.len(), TOOLS.len());
        let convert = tools.iter().find(|t| t.get("name").unwrap().as_str() == Some("convert")).unwrap();
        let schema = convert.get("inputSchema").unwrap();
        assert_eq!(schema.get("required").unwrap().as_list().unwrap().len(), 2);
        assert!(schema.get("properties").unwrap().get("output_folder").is_some());
    }

    struct Fake;
    impl Window for Fake {
        fn call(&self, name: &str, _: &Value) -> Result<Vec<Content>, String> {
            match name {
                "ui_screenshot" => Ok(vec![Content::Text("seen".into()), Content::Image(b"PNG!".to_vec())]),
                _ => Err(format!("{name} refused")),
            }
        }
    }

    #[test]
    fn window_tools_are_listed_and_run_only_with_a_window() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        let list = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let count = |w: Option<&dyn Window>| handle_with(&json::parse(list).unwrap(), w).unwrap().get("result").unwrap().get("tools").unwrap().as_list().unwrap().len();
        assert_eq!(count(None), TOOLS.len());
        assert_eq!(count(Some(&Fake)), TOOLS.len() + WINDOW_TOOLS.len());
        let shot = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ui_screenshot","arguments":{}}}"#;
        let answer = handle_with(&json::parse(shot).unwrap(), Some(&Fake)).unwrap();
        let content = answer.get("result").unwrap().get("content").unwrap();
        assert_eq!(content.at(1).unwrap().get("type").unwrap().as_str(), Some("image"));
        assert_eq!(content.at(1).unwrap().get("data").unwrap().as_str(), Some("UE5HIQ=="));
        // Without a window the name is not a tool.
        let answer = handle(&json::parse(shot).unwrap()).unwrap();
        assert_eq!(answer.get("result").unwrap().get("isError"), Some(&Value::Bool(true)));
    }

    #[test]
    fn every_tool_is_run_and_its_fields_have_known_kinds() {
        for tool in &TOOLS {
            for (name, kind, what) in tool.arguments.iter().chain(tool.optional) {
                let base = kind.split(':').next().unwrap();
                assert!(["file", "save", "folder", "path", "folders", "files", "text"].contains(&base), "{}.{name}: kind {kind}", tool.name);
                assert_eq!(kind.contains(':'), ["file", "save", "files"].contains(&base), "{}.{name}: kind {kind}", tool.name);
                assert!(!what.is_empty());
            }
            // Every required field given, each naming nothing: the tool runs and fails on
            // the missing file, rather than being unknown or asking for a field.
            // The names point into the temporary folder: some tools make their output folder
            // before they find the input missing.
            let missing = std::env::temp_dir().join(format!("3dtocgf_missing_{}", std::process::id()));
            let args: Vec<(String, String)> = tool.arguments.iter().map(|(n, _, _)| (n.to_string(), missing.join(n).to_string_lossy().into_owned())).collect();
            let message = match call(tool.name, &args) {
                Ok(text) => text,
                Err(e) => e,
            };
            assert!(!message.contains("no tool is named") && !message.contains("needs the text argument"), "{}: {message}", tool.name);
            // A missing required field is named.
            if let Some((first, _, _)) = tool.arguments.first() {
                let e = call(tool.name, &args[1..]).unwrap_err();
                assert!(e.contains(first), "{}: {e}", tool.name);
            }
            std::fs::remove_dir_all(&missing).ok();
        }
    }

    #[test]
    fn a_failed_call_is_an_error_result_not_a_protocol_error() {
        let answer = ask(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"inspect","arguments":{"path":"no/such/file.cgf"}}}"#).unwrap();
        let result = answer.get("result").unwrap();
        assert_eq!(result.get("isError"), Some(&Value::Bool(true)));
        let answer = ask(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inspect","arguments":{}}}"#).unwrap();
        let text = answer.get("result").unwrap().get("content").unwrap().at(0).unwrap().get("text").unwrap().as_str().unwrap();
        assert!(text.contains("path"));
        let answer = ask(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#).unwrap();
        assert_eq!(answer.get("result").unwrap().get("isError"), Some(&Value::Bool(true)));
    }

    #[test]
    fn unknown_methods_and_bad_json_are_protocol_errors() {
        let answer = ask(r#"{"jsonrpc":"2.0","id":5,"method":"resources/list"}"#).unwrap();
        assert_eq!(answer.get("error").unwrap().get("code").unwrap().as_f64(), Some(-32601.0));
        let mut out = Vec::new();
        serve("not json\n\n\u{feff}{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"ping\"}\n".as_bytes(), &mut out).unwrap();
        let lines: Vec<&str> = std::str::from_utf8(&out).unwrap().lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("-32700"));
        assert_eq!(lines[1], r#"{"jsonrpc":"2.0","id":6,"result":{}}"#);
    }
}
