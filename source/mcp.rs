//! A Model Context Protocol server over standard input and output.
//!
//! One JSON-RPC message per line in, one per line out. Nothing here opens a network
//! connection; the tools read and write only the paths they are given.

use std::collections::HashSet;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use crate::json::{self, Value};
use crate::report;
use crate::tools;

/// The protocol versions this server speaks, newest first.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// What a client is told about this server when it starts.
const INSTRUCTIONS: &str = "3D to CGF reads, converts and checks #ivo mesh containers (.cgf, .cgfm, .cga, .skin, .skinm, .chr, .dba), binary XML (.mtl, .cdf, .chrparams), textures (.dds) and packs (.pak, .p4k). The usual way: list shows the collections of a .blend file; convert turns an .obj, a .glb or a .blend collection into a mesh with its material file and textures, then reads the result back and compares it with the source; inspect and round_trip check files that exist; export_glb writes any of them as binary glTF to look at. Every path is a file or folder on this computer, and each tool's annotations say whether it writes. Long runs report what they are doing as progress when the request carries a progress token. With --window, the ui_ tools drive the open window while a person watches it: ui_state describes it, ui_click presses its buttons (a button that opens a file chooser takes the path from answer), ui_set fills its fields.";

/// One argument: its name, its kind, and what it is. Arguments are given as text, or as a
/// number or yes/no where the kind says so; the kind says what the value names, for a form
/// to offer the right chooser: `file:<extensions>` a file to read, `save:<extension>` a file
/// to write, `folder`, `path` (a file or a folder), `folders` or `files:<extensions>`
/// (several, separated by ';'), `text`, `number` (above zero), `whole` (a whole number from
/// 1) and `yes` (yes or no).
pub type Field = (&'static str, &'static str, &'static str);

/// How a tool acts on what is around it, as MCP's tool annotations say it. Every tool works
/// on files and folders of this computer only, so none reaches an open world.
struct Hints {
    /// Changes nothing.
    read_only: bool,
    /// May overwrite or remove what is there (only meaningful when not read only).
    destructive: bool,
    /// Calling it again with the same arguments changes nothing more.
    idempotent: bool,
}

const READS: Hints = Hints { read_only: true, destructive: false, idempotent: true };
/// Writes files, replacing any of the same name, the same way each time.
const WRITES: Hints = Hints { read_only: false, destructive: true, idempotent: true };

/// A tool's title for people, and its hints.
fn about(name: &str) -> Option<(&'static str, Hints)> {
    Some(match name {
        "fit_clips" => ("Fit clips to a mesh", WRITES),
        "author" => ("Make clips from key poses", WRITES),
        "parts" => ("Prune, add or swap mesh parts", WRITES),
        "look" => ("Measure and picture clip frames", WRITES),
        "helpers" => ("Add helper nodes to a model", WRITES),
        "material_from" => ("Material file from source materials", WRITES),
        "see_through" => ("Gaps in worn meshes", READS),
        "rig" => ("Put a posed mesh on a skeleton", WRITES),
        "check_skeleton" => ("Check a skeleton against its meshes", WRITES),
        "parts_list" => ("List a mesh's parts", READS),
        "package" => ("Lay out converted files", WRITES),
        "reshape" => ("Reshape a skeleton", WRITES),
        "animation_folder" => ("Change animation folders", WRITES),
        "animation_image" => ("Write the animation header image", WRITES),
        "animation_database" => ("Add animation databases", WRITES),
        "own_skeleton" => ("Give a character its own skeleton", WRITES),
        "character_definition" => ("Write a character definition", WRITES),
        "collisions" => ("Find names the archive holds", READS),
        "pak_build" => ("Build a pack", WRITES),
        "pak_add" => ("Add a file to a pack", WRITES),
        "pak_remove" => ("Remove from a pack", WRITES),
        "archive_list" => ("List an archive", READS),
        "archive_extract" => ("Extract from an archive", WRITES),
        "texture" => ("Texture to PNG", WRITES),
        "inspect" => ("Inspect a mesh file", READS),
        "round_trip" => ("Round-trip check", READS),
        "list" => ("List a .blend file's collections", READS),
        "convert" => ("Convert a model", WRITES),
        "map_bones" => ("Guess a bone mapping", WRITES),
        "export_glb" => ("Export as binary glTF", WRITES),
        "xml" => ("Binary XML as text", READS),
        "ui_state" => ("Describe the window", READS),
        // A press can start a conversion, which writes files.
        "ui_click" => ("Press a button", Hints { read_only: false, destructive: true, idempotent: false }),
        "ui_set" => ("Fill a field", Hints { read_only: false, destructive: false, idempotent: true }),
        "ui_key" => ("Press a key", Hints { read_only: false, destructive: false, idempotent: false }),
        "ui_wait" => ("Wait for the window", READS),
        // With output it writes the picture to a file.
        "ui_screenshot" => ("Picture of the window", WRITES),
        _ => return None,
    })
}

/// The window tools whose answer describes the window, as `ui_state` does.
const DESCRIBE_WINDOW: [&str; 5] = ["ui_state", "ui_click", "ui_set", "ui_key", "ui_wait"];

/// What the window tools that describe the window answer with.
fn window_schema() -> Value {
    let t = |kind: &str| Value::object(vec![("type", Value::text(kind))]);
    let either = |kinds: &[&str]| Value::object(vec![("type", Value::List(kinds.iter().map(|k| Value::text(*k)).collect()))]);
    let button = Value::object(vec![("type", Value::text("object")), ("properties", Value::object(vec![("label", t("string")), ("enabled", t("boolean"))]))]);
    let list_of = |item: Value| Value::object(vec![("type", Value::text("array")), ("items", item)]);
    let side = Value::object(vec![("type", Value::List(vec![Value::text("object"), Value::text("null")])), ("properties", Value::object(vec![("title", t("string")), ("detail", t("string"))]))]);
    Value::object(vec![
        ("type", Value::text("object")),
        (
            "properties",
            Value::object(vec![
                ("busy", t("boolean")),
                ("status", t("string")),
                ("statusIsError", t("boolean")),
                ("elapsed", either(&["string", "null"])),
                ("bar", list_of(button)),
                ("clip", either(&["string", "null"])),
                ("form", either(&["object", "null"])),
                ("report", either(&["object", "null"])),
                ("warnings", list_of(either(&["string", "null"]))),
                ("left", side.clone()),
                ("right", side),
                ("note", t("string")),
                ("timedOut", t("boolean")),
            ]),
        ),
        ("required", Value::List(["busy", "status", "statusIsError", "bar", "warnings", "left", "right"].iter().map(|k| Value::text(*k)).collect())),
    ])
}

/// The schema of one argument.
fn property_schema(kind: &str, what: &str) -> Value {
    let mut schema = match kind {
        "number" => vec![("type", Value::text("number")), ("exclusiveMinimum", Value::Number(0.0))],
        "whole" => vec![("type", Value::text("integer")), ("minimum", Value::Number(1.0))],
        "yes" => vec![("type", Value::text("boolean"))],
        _ => vec![("type", Value::text("string"))],
    };
    schema.push(("description", Value::text(what)));
    Value::object(schema)
}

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
pub const TOOLS: [Tool; 31] = [
    Tool {
        name: "fit_clips",
        description: "Write copies of animation databases fitted to a skinned mesh: where a foot would pass below the ground the ankle is raised and the knee bends to carry it. With made_for the clips are carried onto the mesh's own skeleton first; with own_clips its helper bones are keyed by rules learned from its own clips.",
        arguments: &[
            ("mesh", "file:skin", "The skinned mesh (.skin)."),
            ("animation", "path", "An animation database (.dba), or a folder of them."),
            ("output_folder", "folder", "The folder to write the fitted databases into."),
        ],
        optional: &[
            ("scale", "number", "A factor the places bones move to are multiplied by, for a mesh on an enlarged skeleton, such as 1.139."),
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
            ("standalone", "folder", "A data folder to write each clip into as a single-clip file (.caf) at its own path, in place of the database, for loose files."),
            ("attached", "file:chr", "A skeleton joined to the mesh's where bone names meet (a head's own), whose other bones the script can key, such as the jaw."),
        ],
    },
    Tool {
        name: "check_skeleton",
        description: "Check a skeleton file (.chr) against skinned meshes bound to it: list each bone it rests at another place or turn than the meshes were bound to (helper bones, typically, which bend forearms and shoulders under clips that do not key them), worst first, and write a copy of the skeleton file with those bones resting where the meshes are bound.",
        arguments: &[
            ("skeleton", "file:chr", "The skeleton file (.chr)."),
            ("output", "save:chr", "The corrected copy to write."),
            ("meshes", "text", "The skinned meshes (.skin) bound to it, separated by ; or new lines."),
        ],
        optional: &[("own_clips", "path", "The skeleton's own clips, to say which of those bones they key.")],
    },
    Tool {
        name: "rig",
        description: "Put a posed static mesh (a statue baked from skinned meshes, as .glb or .obj) on a skeleton, as a plan file says: skeleton <file.chr>, and match <material> with <mesh.skin> [<its material>] for each part made from a skinned mesh vertex for vertex. Parts are matched by texture coordinates, the matches give each bone's posed place, every vertex is weighted (matched ones as their skinned mesh, others from the nearest matched) and carried back to the skeleton's rest. Writes a skinned .glb to convert.",
        arguments: &[
            ("model", "file:glb,obj", "The posed static mesh."),
            ("plan", "file:txt", "The plan file."),
            ("output", "save:glb", "The skinned .glb to write."),
        ],
        optional: &[],
    },
    Tool {
        name: "see_through",
        description: "List the bones of skinned meshes worn together (on one skeleton) that can be seen from outside through gaps in them, square to the bone, such as armour without a body under it: the share of directions and which way.",
        arguments: &[("meshes", "text", "The skinned meshes (.skin), separated by ; or new lines; those after the first are carried onto its skeleton by bone names.")],
        optional: &[],
    },
    Tool {
        name: "material_from",
        description: "Write a material file (.mtl) for a mesh (.skin or .cgf) from source material files: for each sub-material of the mesh's own material file, in its order, the sub-material of the same name from the first source that has it, with all its textures and settings. Names no source has are kept as the mesh's file has them and listed.",
        arguments: &[
            ("mesh", "file:skin,cgf", "The mesh whose material file gives the names and order."),
            ("output", "save:mtl", "The material file to write."),
            ("sources", "text", "The source material files (.mtl), separated by ; or new lines."),
        ],
        optional: &[],
    },
    Tool {
        name: "helpers",
        description: "List a static mesh's (.cgf) helper nodes, points such as grips the game finds by name; or, with a list and an output, add, replace and remove them. List lines: <name> <x> <y> <z> [<forward> <right> <left turn>] (metres and degrees in the model's space), <name> from <other.cgf> [<its name>] (as another model has it), or -<name> (take it away). The .cgfm is copied beside the output.",
        arguments: &[("model", "file:cgf", "The static mesh (.cgf).")],
        optional: &[("list", "file:txt", "The helpers to add, replace or take away."), ("output", "save:cgf", "The static mesh to write, with the list.")],
    },
    Tool {
        name: "look",
        description: "Look at a clip on a skinned mesh without the game: for chosen frames (five spread over the clip by default), where the hips, head, hands and feet are and how low and high the posed mesh goes, and a PNG picture of each (front and side views with the ground line) written to a folder; then each arm's and leg's joint angles, reach and warnings over the whole clip.",
        arguments: &[
            ("mesh", "file:skin", "The skinned mesh (.skin)."),
            ("animation", "file:dba,caf", "The animation database or single-clip file."),
            ("output_folder", "folder", "The folder to write the pictures to."),
        ],
        optional: &[
            ("clip", "text", "The clip's name, of a database with several (the first when left out)."),
            ("frames", "text", "Frame numbers, such as 0,10,20."),
            ("own_clips", "path", "The skeleton's own clips, to measure wrists, reach and stretch against."),
            ("played_on", "file:chr", "The mesh's own full skeleton, when the mesh file holds only the bones it is bound to."),
        ],
    },
    Tool {
        name: "parts_list",
        description: "List the parts of a skinned mesh (.skin): each sub-material and the largest connected pieces, with their vertices, triangles, box and the bones they mostly hang on, for choosing parts to prune, add or swap.",
        arguments: &[("mesh", "file:skin", "The skinned mesh (.skin).")],
        optional: &[],
    },
    Tool {
        name: "parts",
        description: "Prune parts of a skinned mesh, add parts of other skinned meshes, or swap one for the other, as a plan file says (lines: prune <choice>; add <other.skin> [<choice>] [in place]; swap <choice> with <other.skin> [<choice>] [in place]; material <file.mtl>). A choice is all, material <name or number>, bone <name>, box <x0 y0 z0 x1 y1 z1> or piece <number>, joined with and. An added part keeps its skinning and is carried onto this mesh's skeleton by its bones; bones and sub-materials this mesh lacks are added. Writes the mesh, its .skinm, and a material file beside it when sub-materials were added.",
        arguments: &[
            ("mesh", "file:skin", "The skinned mesh to change (.skin)."),
            ("plan", "file:txt", "The plan of prune, add and swap lines."),
            ("output", "save:skin", "The skinned mesh to write (.skin)."),
        ],
        optional: &[],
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
            ("scale", "number", "The factor the enlarged files were made with, such as 1.139."),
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
        optional: &[
            ("source", "path", "The game's data: its large archive (.p4k, read only) or a data folder, to check the names against."),
            ("pendulum", "text", "Name beginnings of bone chains (such as strands parts made) to swing as pendulums, separated by ';'. The skeleton file is read under the output folder."),
            ("proxies", "text", "Bones to put collision proxies on, separated by ';', each fitted to the flesh of the skinned meshes under the output folder that hangs on it. The pendulums collide with them, and a check reports strand bones that start inside a proxy and flesh within a strand's reach that no proxy covers."),
            KEY_FROM,
        ],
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
            ("skip_held", "yes", "Yes: leave the files whose names the archive holds out of the pack and list them, instead of refusing."),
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
            ("limit", "whole", "At most this many lines, a whole number; 500 when left out."),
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
            ("materials", "text", "Source material files (.mtl), separated by ; or new lines. Each material is taken, by name, from the first source that has it, with its textures and settings, in the mesh's order."),
            ("body", "file:skin", "A skinned body to put under a skinned model, such as under armour made without one; it must hang only on bones the model's skeleton has."),
            ("height", "number", "How tall the model should stand, in metres, such as 2.18. A static mesh is scaled to it; for a mesh moved onto a skeleton the scale factor is reported and a second set of files is written at that height on an enlarged copy of the skeleton."),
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
                .map(|(name, kind, what)| (*name, property_schema(kind, what)))
                .collect();
            let required = tool.arguments.iter().map(|(name, _, _)| Value::text(*name)).collect();
            let (title, hints) = about(tool.name).expect("every tool has a title and hints");
            let mut entry = vec![
                ("name", Value::text(tool.name)),
                ("title", Value::text(title)),
                ("description", Value::text(tool.description)),
                (
                    "inputSchema",
                    Value::object(vec![
                        ("type", Value::text("object")),
                        ("properties", Value::object(properties)),
                        ("required", Value::List(required)),
                        // An argument the tool does not have is refused, not ignored.
                        ("additionalProperties", Value::Bool(false)),
                    ]),
                ),
            ];
            if DESCRIBE_WINDOW.contains(&tool.name) {
                entry.push(("outputSchema", window_schema()));
            }
            entry.push((
                "annotations",
                Value::object(vec![
                    ("readOnlyHint", Value::Bool(hints.read_only)),
                    ("destructiveHint", Value::Bool(hints.destructive)),
                    ("idempotentHint", Value::Bool(hints.idempotent)),
                    ("openWorldHint", Value::Bool(false)),
                ]),
            ));
            Value::object(entry)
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
        "author" => tools::author(values[0], values[1], values[2], values[3], values[4], optional_path("played_on"), optional_path("other_meshes"), optional_path("standalone"), optional_path("attached")),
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
                proxies: &text("proxies").map(|p| p.split([';', ',', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>()).unwrap_or_default(),
                pendulums: &text("pendulum").map(|p| p.split([';', ',', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>()).unwrap_or_default(),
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
        "parts_list" => tools::parts_list(values[0]),
        "check_skeleton" => {
            let meshes = tools::paths(&words(2));
            if meshes.is_empty() {
                return Err("check_skeleton needs at least one mesh".into());
            }
            tools::check_skeleton(values[0], values[1], &meshes, optional_path("own_clips"))
        }
        "rig" => tools::rig(values[0], values[1], values[2]),
        "see_through" => {
            let skins = tools::paths(&words(0));
            if skins.is_empty() {
                return Err("see_through needs at least one mesh".into());
            }
            tools::see_through(&skins)
        }
        "material_from" => {
            let sources = tools::paths(&words(2));
            if sources.is_empty() {
                return Err("material_from needs at least one source".into());
            }
            tools::material_from(values[0], values[1], &sources)
        }
        "helpers" => tools::helpers(values[0], optional_path("list"), optional_path("output")),
        "look" => tools::look(values[0], values[1], values[2], text("clip"), text("frames"), optional_path("own_clips"), optional_path("played_on")),
        "parts" => tools::parts(values[0], values[1], values[2]),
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
                materials: tools::paths(arguments.get("materials").and_then(Value::as_str).unwrap_or("")),
                body: path("body"),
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
            ("wait", "yes", "Yes: wait until the work the button starts has finished before answering."),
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
        optional: &[("seconds", "number", "How long to wait at most, in seconds; 600 when left out.")],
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

/// Answer one message, or a batch of them (a JSON array), with the window's tools as well when
/// a window is given. A batch's answers come back together as an array, and a batch of
/// notifications only gets none, as JSON-RPC 2.0 has it.
pub fn handle_with(message: &Value, window: Option<&dyn Window>) -> Option<Value> {
    match message {
        Value::List(items) if items.is_empty() => Some(error(Value::Null, -32600, "an empty batch")),
        Value::List(items) => {
            let answers: Vec<Value> = items
                .iter()
                .filter_map(|item| match item {
                    Value::Object(_) => handle_one(item, window),
                    _ => Some(error(Value::Null, -32600, "a batch holds JSON objects only")),
                })
                .collect();
            (!answers.is_empty()).then_some(Value::List(answers))
        }
        Value::Object(_) => handle_one(message, window),
        _ => Some(error(Value::Null, -32600, "a message is a JSON object, or an array of them")),
    }
}

/// A request's id as it must be: a string or a whole number.
fn valid_id(id: &Value) -> bool {
    match id {
        Value::Text(_) => true,
        Value::Number(n) => n.fract() == 0.0 && n.abs() < 9.0e15,
        _ => false,
    }
}

/// The arguments of a call to `tool`, checked: each must be one the tool has, and text.
/// A number or a yes/no is taken as its text, and null as left out.
fn checked_arguments(tool: &Tool, arguments: &Value) -> Result<Value, String> {
    let Value::Object(members) = arguments else { return Err("the arguments must be a JSON object".into()) };
    let mut checked = Vec::new();
    for (key, value) in members {
        if !tool.arguments.iter().chain(tool.optional).any(|(name, _, _)| name == key) {
            let names: Vec<&str> = tool.arguments.iter().chain(tool.optional).map(|(name, _, _)| *name).collect();
            let known = if names.is_empty() { "it takes none".to_string() } else { format!("it takes {}", names.join(", ")) };
            return Err(format!("{} has no argument {key:?}; {known}", tool.name));
        }
        let text = match value {
            Value::Text(text) => text.trim().to_string(),
            Value::Number(_) => value.write(),
            Value::Bool(yes) => (if *yes { "yes" } else { "no" }).to_string(),
            Value::Null => continue,
            Value::List(_) | Value::Object(_) => return Err(format!("{} takes {key:?} as text", tool.name)),
        };
        // A number or a yes/no is checked here, and given to the tool in one spelling.
        let kind = tool.arguments.iter().chain(tool.optional).find(|(name, _, _)| name == key).map_or("text", |(_, kind, _)| *kind);
        let text = match kind {
            "number" => match text.parse::<f64>() {
                Ok(n) if n > 0.0 && n.is_finite() => text,
                _ => return Err(format!("{} takes {key:?} as a number above zero, such as 2.18", tool.name)),
            },
            "whole" => match text.parse::<u64>() {
                Ok(n) if n >= 1 => text,
                _ => return Err(format!("{} takes {key:?} as a whole number from 1", tool.name)),
            },
            "yes" => match text.to_ascii_lowercase().as_str() {
                "yes" | "true" => "yes".to_string(),
                "no" | "false" => "no".to_string(),
                _ => return Err(format!("{} takes {key:?} as yes or no", tool.name)),
            },
            _ => text,
        };
        checked.push((key.clone(), Value::Text(text)));
    }
    Ok(Value::Object(checked))
}

/// Answer one message (a JSON object).
fn handle_one(message: &Value, window: Option<&dyn Window>) -> Option<Value> {
    let id = message.get("id").cloned();
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        // An answer from the client: JSON-RPC never answers one, and this server asks nothing.
        if message.get("result").is_some() || message.get("error").is_some() {
            return None;
        }
        return Some(error(id.filter(valid_id).unwrap_or(Value::Null), -32600, "the message has no method"));
    };
    // A notification gets no answer.
    let id = id?;
    if !valid_id(&id) {
        return Some(error(Value::Null, -32600, "a request's id must be a string or a whole number, not null"));
    }
    let params = match message.get("params") {
        None => Value::Object(Vec::new()),
        Some(p @ Value::Object(_)) => p.clone(),
        Some(_) => return Some(error(id, -32602, "params must be a JSON object")),
    };
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(VERSIONS[0]);
            Value::object(vec![
                ("protocolVersion", Value::text(version)),
                ("capabilities", Value::object(vec![("tools", Value::Object(Vec::new()))])),
                (
                    "serverInfo",
                    Value::object(vec![
                        ("name", Value::text("3dtocgf")),
                        ("title", Value::text("3D to CGF")),
                        ("version", Value::text(env!("CARGO_PKG_VERSION"))),
                        ("websiteUrl", Value::text("https://github.com/LevyBytes/3D-to-CGF")),
                    ]),
                ),
                ("instructions", Value::text(INSTRUCTIONS)),
            ])
        }
        "ping" => Value::Object(Vec::new()),
        // Every tool is listed at once, so no cursor this server could give exists.
        "tools/list" if params.get("cursor").is_some() => return Some(error(id, -32602, "unknown cursor: every tool is listed at once")),
        "tools/list" => tool_list(window.is_some()),
        "tools/call" => {
            // Not finding the tool, or a call that is not shaped as one, is a protocol error;
            // what the tool itself refuses is a result with isError, for the caller to correct.
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(id, -32602, "tools/call needs the tool's name as text"));
            };
            let window_tool = window.and_then(|w| WINDOW_TOOLS.iter().find(|t| t.name == name).map(|t| (w, t)));
            let Some(tool) = window_tool.map(|(_, t)| t).or_else(|| TOOLS.iter().find(|t| t.name == name)) else {
                return Some(error(id, -32602, &format!("unknown tool: {name}")));
            };
            let arguments = match params.get("arguments") {
                None => Value::Object(Vec::new()),
                Some(a @ Value::Object(_)) => a.clone(),
                Some(_) => return Some(error(id, -32602, "tools/call: arguments must be a JSON object")),
            };
            let answer = checked_arguments(tool, &arguments).and_then(|arguments| match window_tool {
                Some((w, _)) => w.call(name, &arguments),
                None => run_tool(name, &arguments).map(|text| vec![Content::Text(text)]),
            });
            // A tool with an output schema gives its answer as structured content as well,
            // which must be the object the schema describes.
            let answer = answer.and_then(|parts| {
                if !DESCRIBE_WINDOW.contains(&name) {
                    return Ok((parts, None));
                }
                let structured = match parts.first() {
                    Some(Content::Text(text)) => json::parse(text).ok().filter(|v| matches!(v, Value::Object(_))),
                    _ => None,
                };
                structured.map(|s| (parts, Some(s))).ok_or_else(|| "the window answered with something other than its description".to_string())
            });
            let (content, structured, failed) = match answer {
                Ok((parts, structured)) => (parts, structured, false),
                Err(message) => (vec![Content::Text(message)], None, true),
            };
            let content = content
                .into_iter()
                .map(|c| match c {
                    Content::Text(text) => Value::object(vec![("type", Value::text("text")), ("text", Value::text(text))]),
                    Content::Image(png) => Value::object(vec![("type", Value::text("image")), ("data", Value::text(base64(&png))), ("mimeType", Value::text("image/png"))]),
                })
                .collect();
            let mut result = vec![("content", Value::List(content))];
            if let Some(structured) = structured {
                result.push(("structuredContent", structured));
            }
            result.push(("isError", Value::Bool(failed)));
            Value::object(result)
        }
        _ => return Some(error(id, -32601, &format!("unknown method {method:?}"))),
    };
    Some(Value::object(vec![("jsonrpc", Value::text("2.0")), ("id", id), ("result", result)]))
}

/// Serve until the input ends.
pub fn serve(input: impl BufRead, output: impl Write + Send) -> io::Result<()> {
    serve_with(input, output, None)
}

fn lock(set: &Mutex<HashSet<String>>) -> std::sync::MutexGuard<'_, HashSet<String>> {
    set.lock().unwrap_or_else(|e| e.into_inner())
}

/// Send `notifications/progress` for one call with the library's progress line each time it
/// changes, until `stopped` says the call has finished or was cancelled. The progress count
/// rises by one with each notice; how much is left is not known.
fn report_progress(token: &Value, stopped: impl Fn() -> bool, output: &Mutex<impl Write>) {
    let (mut count, mut last) = (0u32, String::new());
    let mut ticks = 0u32;
    while !stopped() {
        std::thread::sleep(Duration::from_millis(100));
        ticks += 1;
        if ticks % 5 != 0 {
            continue;
        }
        let line = crate::progress::get();
        if line.is_empty() || line == last || stopped() {
            continue;
        }
        count += 1;
        let notice = Value::object(vec![
            ("jsonrpc", Value::text("2.0")),
            ("method", Value::text("notifications/progress")),
            (
                "params",
                Value::object(vec![("progressToken", token.clone()), ("progress", Value::Number(count as f64)), ("message", Value::text(line.clone()))]),
            ),
        ]);
        if send(output, &notice).is_err() {
            return;
        }
        last = line;
    }
}

/// Write one answer as one line.
fn send(output: &Mutex<impl Write>, answer: &Value) -> io::Result<()> {
    let mut output = output.lock().unwrap_or_else(|e| e.into_inner());
    writeln!(output, "{}", answer.write())?;
    output.flush()
}

/// Serve until the input ends, with the window's tools as well when a window is given.
///
/// Tool calls, alone or in a batch, run on threads of their own beside the reading, so a
/// ping, a list or a cancellation is answered at once while a long call works; answers may
/// come back in a different order from the requests. A cancelled call cannot be stopped
/// part way, but its answer is not sent. When the input ends, the calls still running finish
/// before this returns, so no file is left half written.
pub fn serve_with(input: impl BufRead, output: impl Write + Send, window: Option<&dyn Window>) -> io::Result<()> {
    let output = Mutex::new(output);
    // The ids of the tool calls running (as their JSON text), and of those cancelled.
    let running: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
    let cancelled: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
    std::thread::scope(|scope| {
        for line in input.lines() {
            let line = line?;
            // Some shells (Windows PowerShell 5.1) start piped text with a byte order mark.
            let line = line.trim_start_matches('\u{feff}');
            if line.trim().is_empty() {
                continue;
            }
            let message = match json::parse(line) {
                Ok(message) => message,
                Err(e) => {
                    send(&output, &error(Value::Null, -32700, &format!("not JSON: {e}")))?;
                    continue;
                }
            };
            let method = message.get("method").and_then(Value::as_str);
            if method == Some("notifications/cancelled") {
                // Only a call still running can be cancelled; any other is ignored.
                if let Some(request) = message.get("params").and_then(|p| p.get("requestId")).map(Value::write) {
                    if lock(&running).contains(&request) {
                        lock(&cancelled).insert(request);
                    }
                }
                continue;
            }
            let slow = matches!(message, Value::List(_)) || method == Some("tools/call");
            if !slow {
                if let Some(answer) = handle_with(&message, window) {
                    send(&output, &answer)?;
                }
                continue;
            }
            let key = message.get("id").filter(|id| valid_id(id)).map(Value::write);
            if let Some(key) = &key {
                lock(&running).insert(key.clone());
            }
            // A call that carries a progress token is told what the work is doing as it goes.
            let token = message.get("params").and_then(|p| p.get("_meta")).and_then(|m| m.get("progressToken")).filter(|t| valid_id(t)).cloned();
            let (output, running, cancelled) = (&output, &running, &cancelled);
            scope.spawn(move || {
                let done = AtomicBool::new(false);
                // The progress reporter is joined before the answer is sent, so no progress
                // comes after it.
                let answer = std::thread::scope(|inner| {
                    if let Some(token) = &token {
                        let stopped = || done.load(Ordering::Acquire) || key.as_ref().is_some_and(|k| lock(cancelled).contains(k));
                        inner.spawn(move || report_progress(token, stopped, output));
                    }
                    let answer = handle_with(&message, window);
                    done.store(true, Ordering::Release);
                    answer
                });
                let dropped = key.as_ref().is_some_and(|key| {
                    lock(running).remove(key);
                    lock(cancelled).remove(key)
                });
                if let Some(answer) = answer.filter(|_| !dropped) {
                    // A client that has gone away cannot be told; the reading ends with it.
                    let _ = send(output, &answer);
                }
            });
        }
        Ok(())
    })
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
        assert_eq!(code(&answer), Some(-32602.0));
    }

    fn code(answer: &Value) -> Option<f64> {
        answer.get("error")?.get("code")?.as_f64()
    }

    #[test]
    fn every_tool_is_run_and_its_fields_have_known_kinds() {
        for tool in &TOOLS {
            for (name, kind, what) in tool.arguments.iter().chain(tool.optional) {
                let base = kind.split(':').next().unwrap();
                assert!(["file", "save", "folder", "path", "folders", "files", "text", "number", "whole", "yes"].contains(&base), "{}.{name}: kind {kind}", tool.name);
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
        // An argument the tool does not have is refused by name, as the tool's own error.
        let answer = ask(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"archive_list","arguments":{"archive":"x.pak","limt":"5"}}}"#).unwrap();
        let result = answer.get("result").unwrap();
        assert_eq!(result.get("isError"), Some(&Value::Bool(true)));
        assert!(result.get("content").unwrap().at(0).unwrap().get("text").unwrap().as_str().unwrap().contains("limt"));
        // A number is taken as its text.
        let tool = TOOLS.iter().find(|t| t.name == "archive_list").unwrap();
        let checked = checked_arguments(tool, &json::parse(r#"{"archive":"x.pak","limit":5,"filter":null}"#).unwrap()).unwrap();
        assert_eq!(checked, json::parse(r#"{"archive":"x.pak","limit":"5"}"#).unwrap());
    }

    #[test]
    fn calls_that_cannot_reach_a_tool_are_protocol_errors() {
        for call in [
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"inspect","arguments":"x"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":"x"}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"cursor":"x"}}"#,
        ] {
            assert_eq!(code(&ask(call).unwrap()), Some(-32602.0), "{call}");
        }
    }

    #[test]
    fn ids_batches_and_client_answers_follow_json_rpc() {
        // A null id, or one that is not a whole number, is refused.
        assert_eq!(code(&ask(r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#).unwrap()), Some(-32600.0));
        assert_eq!(code(&ask(r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#).unwrap()), Some(-32600.0));
        // An answer from the client gets none.
        assert!(ask(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#).is_none());
        assert!(ask(r#"{"jsonrpc":"2.0","id":9,"error":{"code":1,"message":"x"}}"#).is_none());
        // A batch is answered as a batch; its notifications get nothing.
        let answer = ask(r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#).unwrap();
        assert_eq!(answer.write(), r#"[{"jsonrpc":"2.0","id":1,"result":{}},{"jsonrpc":"2.0","id":2,"result":{}}]"#);
        assert!(ask(r#"[{"jsonrpc":"2.0","method":"notifications/initialized"}]"#).is_none());
        assert_eq!(code(&ask("[]").unwrap()), Some(-32600.0));
        assert_eq!(code(ask("[1]").unwrap().at(0).unwrap()), Some(-32600.0));
        assert_eq!(code(&ask("7").unwrap()), Some(-32600.0));
    }

    #[test]
    fn every_tool_has_a_title_hints_and_typed_arguments() {
        let list = handle_with(&json::parse(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#).unwrap(), Some(&Fake)).unwrap();
        for tool in list.get("result").unwrap().get("tools").unwrap().as_list().unwrap() {
            let name = tool.get("name").unwrap().as_str().unwrap();
            assert!(!tool.get("title").unwrap().as_str().unwrap().is_empty(), "{name}");
            let hints = tool.get("annotations").unwrap();
            assert_eq!(hints.get("openWorldHint"), Some(&Value::Bool(false)), "{name}");
            // A tool that reads only never overwrites.
            if hints.get("readOnlyHint") == Some(&Value::Bool(true)) {
                assert_eq!(hints.get("destructiveHint"), Some(&Value::Bool(false)), "{name}");
            }
            assert_eq!(tool.get("outputSchema").is_some(), DESCRIBE_WINDOW.contains(&name), "{name}");
        }
        let convert = TOOLS.iter().find(|t| t.name == "convert").unwrap();
        let height = |v: &str| checked_arguments(convert, &json::parse(&format!(r#"{{"height":{v}}}"#)).unwrap());
        assert_eq!(height("2.18").unwrap(), json::parse(r#"{"height":"2.18"}"#).unwrap());
        assert_eq!(height(r#""2.18""#).unwrap(), json::parse(r#"{"height":"2.18"}"#).unwrap());
        assert!(height("0").is_err() && height(r#""tall""#).is_err());
        let pak = TOOLS.iter().find(|t| t.name == "pak_build").unwrap();
        let skip = |v: &str| checked_arguments(pak, &json::parse(&format!(r#"{{"skip_held":{v}}}"#)).unwrap());
        assert_eq!(skip("true").unwrap(), json::parse(r#"{"skip_held":"yes"}"#).unwrap());
        assert_eq!(skip(r#""No""#).unwrap(), json::parse(r#"{"skip_held":"no"}"#).unwrap());
        assert!(skip(r#""maybe""#).is_err());
        let list_tool = TOOLS.iter().find(|t| t.name == "archive_list").unwrap();
        assert!(checked_arguments(list_tool, &json::parse(r#"{"limit":1.5}"#).unwrap()).is_err());
        // The start says who the server is and how to use it, at the newest version it speaks.
        let start = ask(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#).unwrap();
        let result = start.get("result").unwrap();
        assert_eq!(result.get("protocolVersion").unwrap().as_str(), Some("2025-11-25"));
        assert_eq!(result.get("serverInfo").unwrap().get("title").unwrap().as_str(), Some("3D to CGF"));
        assert!(result.get("instructions").unwrap().as_str().unwrap().contains("convert"));
    }

    /// A window that answers every describing tool with a description.
    struct Describing;
    impl Window for Describing {
        fn call(&self, name: &str, _: &Value) -> Result<Vec<Content>, String> {
            Ok(vec![Content::Text(if name == "ui_key" { "not a description".into() } else { r#"{"busy":false,"status":"","statusIsError":false,"bar":[],"warnings":[],"left":null,"right":null}"#.into() })])
        }
    }

    #[test]
    fn describing_window_tools_give_structured_content() {
        let call = |name: &str, arguments: &str| {
            let text = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{name}","arguments":{arguments}}}}}"#);
            handle_with(&json::parse(&text).unwrap(), Some(&Describing)).unwrap().get("result").unwrap().clone()
        };
        let state = call("ui_state", "{}");
        assert_eq!(state.get("structuredContent").unwrap().get("busy"), Some(&Value::Bool(false)));
        assert_eq!(state.get("isError"), Some(&Value::Bool(false)));
        // An answer that is not the described object is an error, not content the schema denies.
        let key = call("ui_key", r#"{"key":"Escape"}"#);
        assert_eq!(key.get("isError"), Some(&Value::Bool(true)));
        assert!(key.get("structuredContent").is_none());
    }

    /// A window whose ui_wait works for a while, saying what it does as it goes.
    struct Working;
    impl Window for Working {
        fn call(&self, _: &str, _: &Value) -> Result<Vec<Content>, String> {
            crate::progress::set("Working out material 1 of 2");
            std::thread::sleep(std::time::Duration::from_millis(700));
            crate::progress::set("Working out material 2 of 2");
            std::thread::sleep(std::time::Duration::from_millis(700));
            crate::progress::clear();
            Ok(vec![Content::Text(r#"{"busy":false,"status":"","statusIsError":false,"bar":[],"warnings":[],"left":null,"right":null}"#.into())])
        }
    }

    #[test]
    fn a_call_with_a_progress_token_is_told_the_progress_before_its_answer() {
        let _alone = crate::progress::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let input = concat!(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ui_wait","arguments":{},"_meta":{"progressToken":"p"}}}"#, "\n");
        let mut out = Vec::new();
        serve_with(input.as_bytes(), &mut out, Some(&Working)).unwrap();
        let lines: Vec<Value> = std::str::from_utf8(&out).unwrap().lines().map(|l| json::parse(l).unwrap()).collect();
        let (answer, notices) = lines.split_last().unwrap();
        assert_eq!(answer.get("id"), Some(&Value::Number(1.0)));
        assert!(!notices.is_empty());
        for (n, notice) in notices.iter().enumerate() {
            let params = notice.get("params").unwrap();
            assert_eq!(notice.get("method").unwrap().as_str(), Some("notifications/progress"));
            assert_eq!(params.get("progressToken").unwrap().as_str(), Some("p"));
            assert_eq!(params.get("progress").unwrap().as_f64(), Some(n as f64 + 1.0));
            assert!(params.get("message").unwrap().as_str().unwrap().starts_with("Working out material"));
        }
    }

    /// A window whose ui_wait takes a while, to see what is answered meanwhile.
    struct Slow;
    impl Window for Slow {
        fn call(&self, _: &str, _: &Value) -> Result<Vec<Content>, String> {
            std::thread::sleep(std::time::Duration::from_millis(400));
            Ok(vec![Content::Text("done".into())])
        }
    }

    #[test]
    fn a_ping_is_answered_while_a_call_runs_and_a_cancelled_call_is_not_answered() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ui_wait","arguments":{}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ui_wait","arguments":{}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
            "\n",
        );
        let mut out = Vec::new();
        serve_with(input.as_bytes(), &mut out, Some(&Slow)).unwrap();
        let lines: Vec<&str> = std::str::from_utf8(&out).unwrap().lines().collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0], r#"{"jsonrpc":"2.0","id":3,"result":{}}"#);
        assert!(lines[1].starts_with(r#"{"jsonrpc":"2.0","id":1,"result""#), "{}", lines[1]);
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
