# 3D to CGF

![3D to CGF: converts OBJ, glTF and .blend models to CGF](.github/readme-banner.png)

A converter and conformance checker for `#ivo` containers: `.cgf` and `.cgfm` static meshes,
`.skin` and `.skinm` skinned meshes, `.chr` skeletons, `.dba` animation databases, split
`.dds` textures, and the binary XML that material files use.

This is early work. Today it converts a Wavefront OBJ, binary glTF or `.blend` model into a static or
skinned mesh with its material file, textures and animation, reads and checks existing
files, exports them to glTF, and shows source and result side by side in a window.

<p align="center"><img src=".github/readme-example.png" width="900" alt="The 3D to CGF window comparing Master Chief: the Master Chief Mark VI collection of a .blend file on the left and the converted .skin on the right, each with 39,251 vertices and 54,669 triangles"></p>

<p align="center"><em>Halo Infinite © Microsoft Corporation. This screenshot was created under Microsoft's "<a href="https://www.xbox.com/en-US/developers/rules">Game Content Usage Rules</a>" using assets from Halo Infinite, and it is not endorsed by or affiliated with Microsoft.</em></p>

## Download

Download `3dtocgf.exe` for Windows (64 bit) from the
[latest release](https://github.com/LevyBytes/3D-to-CGF/releases/latest). Put it in a folder of
its own and run it: nothing is installed, and its licences are built in (`3dtocgf notices`).
Each release is built by this repository's release workflow from the commit its tag marks, with
the SHA-256 of the program in `SHA256SUMS.txt`. On Linux, build the AppImage as below.

## Build

The program is one portable executable, `3dtocgf` (`3dtocgf.exe` on Windows, an AppImage on
Linux), for every use:

- with no arguments it opens the window;
- `3dtocgf mcp` serves every command as Model Context Protocol tools and opens no window;
- `3dtocgf mcp --window` opens the window and serves the tools, together with tools that
  drive the window while a person watches (see [The window](#the-window));
- any other arguments run that command, as below.

On Windows the executable needs nothing beside it: the C runtime is built in (see
`.cargo/config.toml`) and it loads only parts of Windows itself. The window draws with the
WebView2 runtime that Windows 11 and up-to-date Windows 10 include. The web view keeps its
data in `3dtocgf-data` beside the executable when that folder can be written.

Rust 1.85 or newer, and Node.js to build the window's page (its packages are downloaded on
the first build). The library (`source/`) uses only the standard library and makes no
network calls.

```text
cd app
npm install
npm run build
cd ..
cargo build --release -p threedimensionstocgf-app --features custom-protocol
```

The program is `target/release/3dtocgf.exe`. The library's tests run with `cargo test`.
Cargo does not notice a changed file in `app/src-tauri/icons`; after changing the icon,
save `app/src-tauri/build.rs` again so the next build embeds it.

The Linux AppImage is built on Ubuntu 22.04 (WSL works), with the page built as above and
these packages: `build-essential pkg-config patchelf libwebkit2gtk-4.1-dev libssl-dev
libxdo-dev libayatana-appindicator3-dev librsvg2-dev`, and `cargo install tauri-cli`:

```text
cd app/src-tauri
cargo tauri build --bundles appimage --features custom-protocol --config '{"build":{"beforeBuildCommand":""}}'
```

## Use

Convert a model. A model with a skin becomes a `.skin` and `.skinm` pair, any other a `.cgf`
and `.cgfm` pair. PNG pictures become split `.dds` textures, and glTF animations become a
`.dba` database. Everything written is read back and compared with the source:

```text
3dtocgf convert path/to/model.glb path/to/output-folder
```

Move a skinned model onto another skeleton while converting it. The two skeletons need not
share bone names, proportions, rest pose or facing: the mesh is scaled and posed so that its
joints lie on the skeleton's, and its weights move onto the skeleton's bones. Which bone
takes over for which is guessed from the names (several rig naming habits are known) and
written beside the result. The model's own animation clips move with it: at every key each
bone of the skeleton points the way its source bone points, and a travelling bone (the hips
in a walk) keeps its travel, scaled like the mesh. To correct the guess, write it out first,
edit it, and pass it back:

```text
3dtocgf map-bones path/to/model.glb path/to/skeleton.chr path/to/bones.txt
3dtocgf convert path/to/model.glb path/to/output-folder --skeleton path/to/skeleton.chr --bones path/to/bones.txt
```

A material file names its textures by path. By default the names stand alone, which fits
textures sitting beside the material file; name the folder they will sit in where the files
are used to have it written before each name:

```text
3dtocgf convert path/to/model.glb path/to/output-folder --texture-folder objects/props/crate/textures
```

Convert from a `.blend` file. The file is read directly, so Blender does not need to be
installed. A `.blend` file holds many things, so list its collections and name the one to
convert; its mesh objects are merged in their places, with the armature they are bound to:

```text
3dtocgf list path/to/scene.blend
3dtocgf convert path/to/scene.blend path/to/output-folder --collection "Collection name" --skeleton path/to/skeleton.chr
```

A material's pictures are worked out from its shader nodes: where the colour is mixed from
masks, tints and tiled patterns, the nodes are run for every pixel and the result is written
as one colour, one normal and one roughness picture. What is read from a `.blend` file
today: meshes with their first UV map, smooth and flat faces, armatures in their rest pose,
vertex groups as bone weights, object and bone parenting, and materials built from picture,
mix, math, vector math, colour ramp, mapping, clamp, gamma, invert, separate, combine,
noise and bump nodes, in groups nested to any depth. A noise pattern is of the same kind
as the source's (layered gradient noise) but not the same grain, and it is laid over the UV
map when the source lays it over the object. A bump node's height becomes part of the
normal picture, with its depth judged with one size for each material: the mesh's mean width across its UV map. Files saved
compressed (Zstandard, version 3.0 and later) are read, and so are the mesh layouts of
versions before 3.6. Not read yet: files compressed with gzip (before version 3.0),
modifiers other than the armature, custom normals, shape keys and actions; the conversion
says so when it meets one.

Rigs made for animators carry many bones that only steer others. The mapping guess leaves
those out: when the mesh has weights, only bones that hold weight, or lead to ones that do,
are mapped. A spine chain that runs on through the neck and head is split at the height of
the shoulders, and a spine's first bone stands in for a hips bone the source lacks. A rigid
piece hung on a bone without a mapping (armour on a control bone) follows the mapped bone
nearest to it.

Print the structure of a file. For a `.cgf`, `.cga` or `.skin` file, the geometry companion
beside it (the same name with an `m` added) is printed too:

```text
3dtocgf inspect path/to/mesh.cgf
```

Read every file under a folder, write each one back, and count how many come back byte for
byte. Meshes are also decoded, encoded again and built again from scratch:

```text
3dtocgf round-trip path/to/folder
```

Write a mesh as binary glTF, with bones, weights and pictures when it has them. A `.chr`
skeleton is written as a stick figure. An animation database named last, or one beside the
mesh with the same name, adds its clips:

```text
3dtocgf export-glb path/to/mesh.skin path/to/mesh.glb path/to/clips.dba
```

Print a binary XML file (`.mtl`, `.cdf`, `.chrparams`) as text:

```text
3dtocgf xml path/to/material.mtl
```

Serve every command to an AI assistant as Model Context Protocol tools, over standard input
and output (`fit_clips`, `author`, `package`, `reshape`, `animation_folder`,
`animation_image`, `animation_database`, `own_skeleton`, `character_definition`,
`collisions`, `pak_build`, `pak_add`, `pak_remove`, `archive_list`, `archive_extract`,
`texture`, `inspect`, `round_trip`, `list`, `convert`, `map_bones`, `export_glb` and
`xml`). The window's Tools… button offers the same
commands as forms, built from the same list, with a chooser for each file and folder; the
command line, the tools and the forms report the same text:

```text
3dtocgf mcp
```

Exit codes: 0 success, 1 a file failed, 2 wrong usage.

### Feet on the ground

Animations made for a skeleton hold its ankle joints at their own height above the ground.
A mesh moved onto the skeleton whose sole is thicker or thinner than that height, or whose
foot points another way than the skeleton's foot bone, would sink into the ground, float
or stand on its toes. So after the move each foot is turned about its ankle joint until
its sole lies level, and everything below the ankle is then moved, in its own shape, until
the sole is on the ground (z = 0); the legs between ankle and hips are shortened or
lengthened evenly to take up the difference. The conversion says how far it turned and
moved them.

### Height

`convert --height <metres>` (MCP `height`, a field in the window's form) says how tall the
model should stand, from the ground (z = 0) to its top.

- A static mesh, or a skinned mesh that keeps its own bones, is scaled to that height.
- A mesh moved onto a skeleton keeps the skeleton's size, so that animations made for the
  skeleton play on it. The conversion reports how tall it stands there and the factor to
  scale the placed character by. It also writes a second set of files at the height:
  `<name>_tall.skin`, `<name>_tall.skinm`, `<name>_tall.dba` when there are clips, and
  `<name>_tall_skeleton.chr`, a copy of the skeleton file with its bones enlarged by the
  same factor (its other chunks are carried as they are). An animation made for the
  skeleton's own size that carries bone places would pull the tall mesh back to that size.

### Feet through animation, and a ready-to-use layout

A clip rolls the foot at heel strike and toe-off for the foot it was made with. A longer
or thicker-soled boot on the same bones swings its heel or toe below the ground.

- `3dtocgf fit-clips <mesh.skin> <animation.dba or folder> <out folder> [--scale <factor>]`
  writes copies of animation databases fitted to a skinned mesh. Each frame is played on
  the mesh; where the lowest point of a foot would pass below the ground, that ankle is
  raised by just that much, the knee bending and the thigh swinging to carry it, bone
  lengths unchanged and the foot keeping the angle the clip gave it. A leg that never goes
  under keeps its keys; one that does gets a key on every frame for its thigh, calf and
  foot. Left as they are: clips not on level ground (the skeleton's own feet go below it:
  slopes, steps down) and clips laid over others (names ending `_add` or `_additive`).
  With `--scale`, the places bones move to are multiplied by the factor, for a mesh on an
  enlarged copy of the skeleton.
- `3dtocgf package <converted folder> <name> <out folder> <place> <skeleton.chrparams>
  [<animation folder> <its path in use>] [--scale <factor>]` lays converted files out
  under a root folder by the paths they are used by: the mesh, material and textures
  under `<place>` with the material's texture paths written in full, and a character
  definition (`<name>_standard.cdf`) on the skeleton's own file. When the conversion wrote
  an enlarged set (`--height`), it also writes `<name>.cdf` on the enlarged skeleton, that
  skeleton's parameters file (a copy of the given one whose animation folder is swapped for
  `Animations/Characters/<name>`), and the given animation databases fitted to the mesh's
  feet, enlarged and with their clips renamed into that folder. Animation folders the
  parameters file names that were not given stay as they are, at the skeleton's own size.
  With `--archive <.p4k or Animations.img>` it also writes `Animations/Animations.img`
  under the root folder, with a record for every clip of the package's databases (see
  `animation-image`). The engine reads one such image, so when several packages go into
  the same data folder, write it once with `animation-image` over all of them.

### A mesh made for another skeleton

Animation keys turn each bone from its rest direction. A clip made for one skeleton twists
a mesh on a skeleton whose bones rest in other directions, even where the bones share
names.

- `3dtocgf reshape <mesh skeleton.chr> <animated skeleton.chr> <mapping.txt> <out folder>
  <name> <mesh.skin>...` leaves the meshes where they are and makes a copy of the animated
  skeleton to fit them: the copy keeps that skeleton's bone names, order and rest
  directions, and each bone the mapping pairs is moved to where the mesh's bone sits. A
  bone without a pair keeps its place under its parent, stretched as the parent's bone
  grew. The meshes' weights go to the paired bones; a bone the mapping leaves out hands
  its weights to the nearest paired bone above it, so a joint the animated skeleton lacks
  (an extra joint in a leg) becomes a fixed bend. It writes `<name>_skeleton.chr` and each
  mesh under its own name, vertices and material name unchanged. The mapping is a text
  file of `mesh bone = animated bone` lines.
- `3dtocgf fit-clips ... --made-for <animated skeleton.chr>` then carries that skeleton's
  clips over to the reshaped copy. Places bones are moved to are re-based on the copy's
  rest places and scaled by how much each bone's offset grew. Because the copy's legs have
  other proportions, each ankle is put where the original's ankle goes (its place over the
  ground scaled by the stride, its height by how much higher the copy's ankle rests) and
  the leg is bent to reach it, before feet are held above the ground as usual.

Reshaping replaces the mesh's skeleton, so clips made for the mesh's own skeleton (a face,
poses of its own) stop fitting. To keep those, leave the skeleton and its meshes alone and
carry the other skeleton's clips over to it instead:

- `3dtocgf fit-clips <mesh.skin> <clips> <out folder> --made-for <the clips' skeleton.chr>
  --played-on <the mesh's skeleton.chr> [--other-meshes <folder>] [--rename <from>=<to>]`.
  When the two skeletons share bone names but rest in other directions, each clip is
  carried bone by bone: a shared bone is turned, from its own rest direction, by as much
  as the clip turns the other skeleton's bone from its rest direction. A bone the clips'
  skeleton lacks (an extra leg joint, extra toes) stays a fixed bend. A bone the clip moves
  keeps its direction from its parent, at a distance scaled to this skeleton. Bones that
  only hold numbers for the game (blend weights) keep their keys. Overlay clips (names
  ending `_add` or `_additive`), whose keys are turns and moves under the parent, are
  restated under this skeleton's parents. Feet are then fitted as above.
- `--played-on` names the skeleton file the clips play on, which can hold more bones than
  one mesh hangs on, so the clips are made for all of them. A mesh can be bound to helper
  bones at other places than the skeleton file rests them at, because the skeleton's own
  clips key those bones on every frame; the carried clips key each such bone to stay where
  the mesh has it. `--other-meshes` adds the bones only other meshes of the skeleton use.
- `--own-clips <folder>` names the skeleton's own clips (single-clip files and databases).
  Bones the carried clips lack (muscle bones) then move as the rig that made those clips
  moves them. For each such bone a rule is worked out from the own clips and scored
  against them: its place is fixed under its parent, or slides with other bones; one of
  its own lines points at another bone (a muscle's two ends point at each other), with its
  roll held toward lines fixed in nearby joints, or by the shortest turn. Where no exact
  rule fits, the place or turn is taken from the own frames whose pose of a nearby joint
  is closest, when leaving each clip out in turn shows that this predicts it better than
  keeping the bone still. A bone that only swings on its own joint (a toe) is left alone.
  The rules are printed, each with what it leaves unexplained in the own clips, and the
  bones are keyed on every other frame after the feet are fitted.
- `3dtocgf animation-database <skeleton.chrparams> <out.chrparams> <path>` writes a copy of
  the skeleton's parameters file that also loads the carried databases. Nothing else of
  the skeleton changes: its file, its meshes and its own clips are used as they are.
- `3dtocgf animation-image <original> <out.img> <data folder>...` writes a copy of the
  animation header image (`Animations/Animations.img`) with one record added for every
  clip of every `.dba` under the data folders. The engine reads that image when it starts,
  and a clip without a record there gets no id in a character's animation set.
  `<original>` is the image itself, or a `.p4k` archive to read it from; the archive is
  only read. The image's own records and the bytes after them stay as they are.

  The image is an `#ivo` file with one chunk (kind 0x370275B7, version 0x902): a record
  count, then 308-byte records. A record holds the clip index entry's flags, the clip's
  path (256 bytes), the CRC-32 of that path, the CRC-32 of the database's path under the
  data folder, frames per second, controller count, the entry's reserved word, the last
  frame as a float, and the start rotation and position. The layout was checked by
  comparing a shipped database's whole group of records with its clip index, field by
  field. A database's clips are named `<database path without .dba>/<clip>.caf`, as
  shipped databases name theirs.

With `--own-clips`, `fit-clips` also plays each own clip back with its helper bones keyed
by rule instead of by the clip and prints how far the whole mesh is from the clip as
made: with the rules from every clip, with rules worked out without that clip, and with
the helper bones held still.

### Packs mounted beside the game's archive

An engine can mount a pack (`.pak`, an ordinary ZIP) beside its own large archive. Such a
pack can only add files: where the archive already holds a name, the archive's copy is the
one used, and the pack's is ignored without a word. These commands make a package safe to
mount that way. The game's archive is only ever read.

- `3dtocgf collisions <data folder> <archive.p4k>` lists the files of a package whose
  names the archive already holds, and whether its copy has the same bytes.
- `3dtocgf own-skeleton <data> <skeleton.chr> <new name> <out folder> [--params <file>]
  [--character <stock.cdf>] [--character-name <name>]` gives a stock character a skeleton
  of its own name: `<new name>.chr` is the stock skeleton byte for byte, and
  `<new name>.chrparams` beside it is `--params` (such as one `animation-database` wrote)
  or the stock one. With `--character`, a copy of that definition names the new skeleton.
  A changed parameters file then adds to the game's data instead of replacing a stock one.
- `3dtocgf character-definition <out folder> <path.cdf> <skeleton.chr> <mesh.skin>...
  [--source <data>]` writes a character definition from scratch, for a character the game
  assembles without one: the skeleton and the skinned meshes on it, each with its material
  (after `=`, or the `.mtl` of its name beside it). With `--source`, every file it names
  must exist in the game's data or under `<out folder>`.
- `3dtocgf pak build <data folder> <out.pak> [--prefix Data] [--against <archive.p4k>]`
  packs every file under a data folder by its path below it, stored as it is, and reads
  every entry back. With `--against`, a name the archive holds is refused and nothing is
  written; with `--skip-held` too, such files are left out of the pack and listed. `pak add`, `pak remove` and `pak list` change or list a pack; it is checked
  after every change. Removing the pack undoes it.
- `3dtocgf archive list <archive> [--filter <text>]` and
  `3dtocgf archive extract <archive> <name or folder/> <out>` read a pack or the game's
  archive.

Every command that takes the game's data (`<data>`, `--source`, `--against`) refuses a
name the data already holds, so nothing is written that a mounted pack would leave unused.

Some entries of the large archive are encrypted. Their key is not part of this program: to
read one, give `--key-from <path>` with any command (`key_from` in the MCP tools and the
window's forms, with File… and Folder… choosers). The path is your copy of
[StarBreaker](https://github.com/diogotr7/StarBreaker)'s source, cloned or downloaded and
unpacked, or a file holding the key (as 16 `0x` bytes, 32 hex digits, or the 16 bytes
themselves). The key is looked for first where StarBreaker keeps it
(`crates/starbreaker-p4k/src/crypto.rs`), then in the folder's other source and text files, and
used only when its SHA-256 is the one the program checks for. When it is not found, the
message says what was looked through and why nothing fitted. A key once found is kept until
the program ends. Listing an archive and reading its unencrypted entries need no key.

### Clips from a script of key poses

`3dtocgf author <mesh.skin> <script.txt> <out.dba> --made-for <skeleton.chr> --own-clips
<folder> [--played-on <skeleton.chr>] [--other-meshes <folder>]` makes new clips for a
skinned mesh on its own skeleton. The script names clips and gives key poses on frames;
between keys the pose is blended on every frame, and a hand or foot that both keys place
is placed again on each frame, so it stays planted. Helper bones follow by the rules of
`--own-clips`. Beside the database a second one, `<name>_keys.dba`, holds each key pose as
a clip of one frame, brought back over the middle of the ground, to look at.

The figure faces +y, its right is +x, up is +z; metres and degrees.

```text
folder <path the clips are named under; they go in a folder named after the database file within it>
clip <name> [fps <n>]
base <own clip> [<frame>]            the pose the first key starts from
key <frame> [smooth|linear|accel|decel]   how the pose arrives at this key
  from <own clip> <frame>            start this key from an own clip's pose
  like <frame>                       the pose of an earlier key, as it is (for loops)
  hips <x> <y> <z>                   where the hips are
  move <dx> <dy> <dz>                the hips moved from where they were
  lean <forward> <right> <left turn> the hips turned
  spine <forward> <right> <left turn>   spread over the spine bones
  head <forward> <right> <left turn>    spread over the neck bones and the head
  hand right|left <x> <y> <z> [elbow <x> <y> <z>] [turn <f> <r> <l>]
  foot right|left <x> <y> <z> [knee <x> <y> <z>] [turn <toes down> <right> <left turn>]
  free hand|foot right|left          stop placing that hand or foot
  shaft right|left <x> <y> <z>       the line across the knuckles follows this direction
  point right|left <x> <y> <z>       the fingers' direction
  fingers right|left curl <degrees> | <own clip> <frame>
  turn <bone> <forward> <right> <left turn>
```

A key starts from the key before it, so each key states only what changes. Leans add to
what is there; a hand's or foot's `turn` counts from how it rests.

`export-glb` also takes a single-clip file (`.caf`) as its animation, to view a skeleton's
own clips. Such files are read, not written.

### Materials

- **Metal.** A source material says how much of each point is bare metal (the Metallic
  input of a `.blend` shader, the metal channel of glTF). Where there is any, the surface
  colour is split in two as these material files want it: a colour texture that is dark
  where the metal is, and a reflection colour texture (`_spec`, slot 4) that holds the
  metal's colour there and 4% elsewhere. A material without metal is written as before.
  Gloss from a roughness picture sits beside the normal texture and is used whole.
- **Layered materials.** `--layers <folder>` names a folder that holds a layer library:
  layer files under `materials/layers`, each a shared surface such as a painted metal or a
  rubber with its own tiling textures. Each textured material then becomes a layered
  material in place of a plain one. Its surface is sorted into up to four zones of like
  colour, metal share and gloss; each zone gets the library layer that comes nearest once
  tinted (a coloured surface is taken as painted metal, a dark matte one as rubber, bare
  metal as polished or scratched metal by its gloss); and a blend texture (`_blend`) says which
  zone is where. Detail of the source's colour finer than its zones is not carried: the
  shader lays a colour decal over the layers by a second UV set, which converted meshes do
  not have. No layer file is copied: the material file names them
  by their library path. The library is the user's own; nothing from one is in this
  repository.
- `3dtocgf texture <file.dds> <out.png>` writes a stored texture as a picture.
- The compare view and `export-glb` find a converted material's layers only in a folder
  above the converted file that holds them by their library path. Layered materials are
  shown flat: each layer as its mean colour, reflection and gloss, without its tiling detail.

## The window

The window shows a source model and its converted form side by side, moved by one camera.
**Convert…** opens a form for the source file, the collection to take when the source is a
`.blend` file, the output folder, and optionally a skeleton to move the model onto and a
bone mapping file; the result then shows beside its source, with the conversion's warnings.
**Open source…** and **Open converted…** show a file on one side without converting it; for a
`.blend` file a form lists its collections, and the one chosen is shown.
**Animation…** plays an animation database on both sides in step, with a list to pick the
clip. **Turn right side** turns the converted model a quarter turn, for when the skeleton
it was moved onto faces another way than the source.

**Tools…** opens a form for any of the program's commands, built from the same list the MCP
server gives, with a chooser beside each file and folder field. Every field can also be
typed into.

### Driving the window over MCP

`3dtocgf mcp --window` opens the window and serves MCP on standard input and output, so an
assistant can work the window while a person watches it. Beside the command tools it
offers:

- `ui_state`: what the window shows (the bar's buttons, the open form's fields with their
  values and choices and what it still needs, the last report, the status line, how long a
  run has taken, warnings, the models on each side);
- `ui_click`: press a button by its label. A button that opens a file or folder chooser
  takes the path from `answer` instead of showing the system's dialog, so every step can be
  driven; `wait: true` waits for the work it starts;
- `ui_set`: type into a field, or pick an entry of a list (the command, a `.blend` file's
  collection, the animation clip);
- `ui_key`: press a key; Escape closes the open form or warnings list;
- `ui_wait`: wait until the window's work has finished;
- `ui_screenshot`: a picture of the window as it is on screen.

The window acts on these exactly as on a person's clicks, through its own buttons and
fields. The program ends when the MCP input ends.

Both servers speak MCP versions 2025-11-25, 2025-06-18, 2025-03-26 and 2024-11-05. Each
tool says in its annotations whether it only reads or writes files. The `ui_` tools that
describe the window also give that description as structured content. A call that carries a
progress token is sent what the work is doing as it changes, such as "Working out material
7 of 23".

The compare view is adapted from the viewer in StarBreaker; its licence is in
`app/THIRD_PARTY/StarBreaker-LICENSE.txt`.

## What is checked

| Part | How it is handled |
| --- | --- |
| Container header and chunk table | Parsed, then laid out again from the chunks alone |
| Geometry, mesh info, material name, export flags, detail distances, node tree, compiled bones (version 0x900), clip data, clip index | Decoded field by field and re-encoded |
| Binary XML | Parsed into a tree and written again |
| Split textures | Joined from their files and split again |
| Vertex data | Decoded to real values and encoded again; static and skinned meshes are also built again from scratch and compared |
| Bones | Places relative to the parent, and both ids, worked out again and compared |
| Animation rotations | Unpacked and packed again |
| Every other chunk | Carried as bytes, so only the container layout is tested |

Decoded chunks are also checked for internal consistency: submesh ranges inside the index
and vertex counts, every index inside the vertices, parents before children in a skeleton,
normals on the same side as their triangles.

## Known limits of converted files

- Whether a program that loads these formats accepts the converted files is not verified.
- No collision data is written; the layout of that chunk is not decoded yet.
- No lower detail levels are written.
- Moving a mesh onto another skeleton scales the whole mesh by one factor; where limb
  proportions differ, the mesh is squeezed or stretched around the joints. Source bones
  without a counterpart hand their weights to the nearest mapped ancestor, or to the mapped
  bone nearest the part of the mesh they hold, so helper bones (twist, muscle) of the
  source are lost and those of the target are not used. In a moved
  animation those unused target bones stay at rest. A bone that travels (the hips in a
  walk) has its travel scaled by how the two skeletons' leg lengths compare, so a step
  covers the ground the legs reach; feet are not locked in place beyond that, so where
  the proportions within a leg differ they may still slide a little.
- Pictures must be PNG or JPEG (baseline or progressive; arithmetic-coded, lossless,
  12-bit and four-channel JPEG files are refused with a warning). Sizes are brought down
  to a power of two. BC7 textures are read, for viewing and checking; none are written.
- A normal picture's green channel is turned over on the way in (and back for viewing):
  source pictures lean up the picture with more green, while the tangent frames of stored
  meshes have their third direction pointing down it (measured by `round-trip`, which
  prints the count). That the loading program reads the frames this way is reasoned from
  the files, not seen.
- Layered materials are built from what stored ones show: in a blend texture red, green
  and blue mean base layers 1, 2 and 3 and black means layer 4 (checked on seven stored
  materials that leave layers out, against their meshes). No wear layers, wear texture or
  height texture are written, because which way a wear texture runs is not proved. The
  layer for a zone is chosen by measured colour and gloss and by words in its name, so
  check the choice in the material file (`3dtocgf xml`). A light emitted by the source
  (visor or lamp glow) is not carried over.
- Fitted clips are checked by playing them on the mesh here, not in the program that
  loads them. Every rotation is packed again, so keys differ from the source's by the
  packing step. Animation events are found by clip name, so clips renamed into a folder of
  their own no longer match the event file's names.
- One skin per glTF file is read. Scale keys in animations are left out.
- Several fields are written by rules read off existing files without knowing what reads
  them: a node's id, the export identifier, the distance words, the size word of an
  animation clip, and the reserved words of a texture header.

## Tests

```text
cargo test
```

The unit tests build their own small files. Real files are never part of this repository;
`3dtocgf round-trip <folder>` checks a folder of them. `tests/rules.rs` checks the
repository itself: one version number in every manifest, the program's names and identifier,
links to the repository, LF line endings, and that no code reads environment variables.

## Contributing

Pull requests are accepted from approved contributors only, after an issue the maintainer
reviews together with the contributor's GitHub account; see
[CONTRIBUTING.md](.github/CONTRIBUTING.md). Report a security problem privately, as
[SECURITY.md](SECURITY.md) describes.

## Licence

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

The program is built from Rust and JavaScript packages under their own licences.
[THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) lists them with every licence and notice text
they carry, including the WebView2 loader from Microsoft's WebView2 SDK, which is linked into the
Windows program. The program carries the same text, so a copy of it needs nothing beside it:
`3dtocgf notices` prints NOTICE, LICENSE and THIRD_PARTY_NOTICES.txt. After a change to
`Cargo.lock` or `app/package-lock.json`, run `python scripts/notices.py write` (after `npm ci` in
`app`) with the toolchain the release workflow names; the release workflow refuses a file that is
not current.

## Acknowledgements

This project rests on years of work by Markemp on
[Cryengine Converter](https://github.com/Markemp/Cryengine-Converter), the long-standing
converter for these formats, which I have depended on for years. Reading it guided this
project's development: the chunk container and its headers, the `#ivo` variant and the
geometry it holds. No code is copied or translated from it (it is under the GPL, version 2).

Knowledge of these formats also comes in large part from reading
[StarBreaker](https://github.com/diogotr7/StarBreaker) by Diogo Trindade (MIT licence), which
itself builds on Cryengine Converter, above all the layout of animation data and of packed
archives (their extra fields and encryption flag). The key of encrypted entries is read from
your own copy of StarBreaker's source (see `--key-from`), not kept in this repository.
