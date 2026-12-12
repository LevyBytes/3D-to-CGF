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

The [latest release](https://github.com/LevyBytes/3D-to-CGF/releases/latest) has the program
for Windows and Linux. Nothing is installed, and its licences are built in (`3dtocgf notices`).

- **Windows** (64 bit): `3dtocgf.exe`. Put it in a folder of its own and run it.
- **Linux** (64 bit, x86): the `.AppImage` file. Make it executable (`chmod +x`) and run it.
  It mounts itself with FUSE: if it says it cannot, install your system's FUSE package
  (`fuse3` on Ubuntu), or start it with `--appimage-extract-and-run`. It was built on
  Ubuntu 22.04 and carries the libraries it needs beyond the system's usual graphics, X,
  Wayland and C libraries, with their copyright files under `usr/share/doc` inside it.

The maintainer builds each release from the commit its tag marks and publishes it as an
immutable GitHub release: once published, its files and its tag cannot be changed. GitHub
shows each file's SHA-256 beside it, and the GitHub CLI checks a downloaded file against the
release: `gh release verify-asset <tag> <file> -R LevyBytes/3D-to-CGF`.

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
`.dba` database. Vertex colours are carried into the mesh: glTF's `COLOR_0`, an OBJ
colour after a position (`v x y z r g b`), and a `.blend` mesh's colour attribute (the one
it renders with). They are stored sRGB-encoded, as painted; a model without them is written
white. The alpha of every vertex is its part's sub-material number taken from 255 (254 for
sub-material 1, 243 for 12), as stored meshes carry it: layered materials read it to tell
their sub-materials apart, and draw all but the first flat black without it. A source's own
alpha is replaced, with a warning. Everything written is read back and compared with the source:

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
today: meshes with their first UV map and colour attribute, smooth and flat faces, armatures in their rest pose,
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
  enlarged copy of the skeleton. The feet-lock bones are keyed again to follow the fitted feet.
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
  keeps its direction from its parent, at a distance scaled to this skeleton. The upper arm,
  forearm, thigh and shin are then swung about their joints to point, in the body's frame
  (up the chest to the neck and across the shoulders, or up from the hips and across
  them), as the clip's figure points them, keeping their twist. A figure whose arms rest
  hanging back then holds its arms in front of its trunk where the clip's figure does. For
  each clip the output gives how far in front of the chest each hand is, as made and
  fitted. Bones that only hold numbers for the game (blend weights) keep their keys. Overlay clips (names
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
  clip of every `.dba` under the data folders, and for every single-clip file (`.caf`) under
  them, under its own path and with no database, as the game's own single-clip files have
  it. The engine reads that image when it starts,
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
<folder> [--played-on <skeleton.chr>] [--other-meshes <folder>] [--standalone <data folder>]
[--attached <skeleton.chr>]`
makes new clips for a
skinned mesh on its own skeleton. The script names clips and gives key poses on frames;
between keys the pose is blended on every frame, and a hand or foot that both keys place
is placed again on each frame, so it stays planted. Helper bones follow by the rules of
`--own-clips`. The feet-lock bones the skeleton file has (`RightFoot_IKLock`, `LeftFoot_IKLock`,
which its parameters file names in `FeetLock_Definition`) are keyed on every frame at the feet,
as the game's own clips key them; without them the engine holds the feet at those bones' rest
places, so a lifted foot stays down and the leg stretches. Beside the database a second one,
`<name>_keys.dba`, holds each key pose as a clip of one frame, brought back over the middle
of the ground, to look at.

The engine registers an animation database only when its archive holds the file, so clips
in a loose `.dba` never play. With `--standalone <data folder>` each clip is written instead
as a single-clip file (`.caf`) at its own path under that folder, which the engine streams
from loose files; then `animation-image` over the folder gives each its record.

A head can have a skeleton of its own that the engine joins to the body's where bone names
meet (a face's `Face` bone, say), so a body clip drives its jaw. `--attached <skeleton.chr>`
adds that skeleton's other bones, so `turn` and `jaw` can key them: `jaw <degrees>` turns
the `Jaw` bone about the hinge, the x axis of the bone it hangs from.

The figure faces +y, its right is +x, up is +z; metres and degrees.

```text
folder <path the clips are named under; they go in a folder named after the database file within it> [exact]
                                     (exact: the clips are named <path>/<clip>.caf as given, for a skeleton
                                     that reads its clip files from that folder)
clip <name> [fps <n>]
lag <frames>                         places on bones follow the body this many frames late
in place [forward]                   keep the figure where it starts; its travel is written out
fingers alive <degrees>              hands never still (see below)
base <own clip> [<frame>]            the pose the first key starts from
key <frame> [smooth|linear|accel|decel]   how the pose arrives at this key
  from <own clip> <frame>            start this key from an own clip's pose
  like <frame>                       the pose of an earlier key, as it is (for loops)
  hips <x> <y> <z>                   where the hips are
  move <dx> <dy> <dz>                the hips moved from where they were
  lean [to] <forward> <right> <left turn>   the hips turned
  spine [to] <forward> <right> <left turn>  spread over the spine bones
  head [to] <forward> <right> <left turn>   spread over the neck bones and the head
  hand right|left <x> <y> <z> [on <bone>] [elbow <x> <y> <z>] [turn <f> <r> <l>]
                                     (on: from that bone, along the figure's directions as
                                     the bone has them, so the hand moves with the body)
  wrist right|left <forward> <right> <left turn>  the hand's turn on the forearm, from rest
  foot right|left <x> <y> <z> [on <bone>] [knee <x> <y> <z>] [turn <toes down> <right> <left turn>]
  free hand|foot right|left          stop placing that hand or foot
  shaft right|left <x> <y> <z>       the line across the knuckles, from the index finger's
                                     first knuckle to the little finger's
  point right|left <x> <y> <z>       the fingers' direction, from the wrist to the middle of
                                     those two knuckles
  fingers right|left curl [to] <degrees> | relax | <own clip> <frame>
                                     (to: from rest, not added; relax: as a hand hangs)
  turn <bone> <forward> <right> <left turn>   any bone, by name
  jaw <degrees>                      the mouth opened so far from rest (0 closes it)
  picture                            draw this key beside the output (see below)
```

A key starts from the key before it, so each key states only what changes. Leans add to
what is there. With `to`, a lean is set from rest instead: the hips from upright, the spine
on the hips, the neck and head on the chest. That makes it easy to spin first and fall
after without adding the turns up by hand. A hand's or foot's `turn` counts from how it
rests. The line `author` prints on each key gives the hips', chest's and head's turn in
all, in the same three numbers.

A hand placed `on` a bone of the trunk (`on Spine3`, `on Hips`) rides with it between keys
instead of holding still in space. With `lag` it follows that bone a few frames late, so
the arms trail the trunk's moves. Between a place on a bone and one in space the hand
blends through space.

Fingers blend between keys like every bone, with the key's ease, and a `fingers` line holds
until the next one. `fingers right relax` gives a hand as it hangs: each joint, the first
knuckle and the fingertip included, curls a little from rest, more toward the little finger.
With `fingers alive <degrees>` in a clip, every key that does not set a hand's fingers gets
the relaxed hand, and every other such key curls it that many degrees more, so the hands
are never still.

A clip with `in place` is written with the figure staying where it starts. The hips' travel
over the ground is taken out of every frame (with `in place forward`, only the forward
part). The travel is written as `<database>_<clip>_travel.txt` beside the output: one line
per frame giving the metres right, forward and up from frame 0. A scene or the game's
movement can then carry the figure along it. Feet held in space slide back by the travel in
the clip; the carrying puts them back.

A placed hand keeps its turn on the forearm, so the wrist does not bend as the arm or trunk
moves; between keys that turn blends evenly, with no jump at the wrist. `wrist` sets it
along the figure's own directions as the forearm has them. A hand's `turn`, `point` and
`shaft` are worked out after every other line of the key, so their order does not matter:
`point` alone or `shaft` alone turns the hand the least way to match, and with both the
fingers point exactly and the knuckle line comes as near the shaft as that allows (exactly,
when the two are square to each other).

Each clip is read on every frame once it is made. For each arm and leg, `author` prints:

- how far the elbow or knee folds;
- how far the wrist or ankle is from the nearest way the skeleton's own clips hold it (from
  rest when there are none);
- how far the hand or foot is from the shoulder or hip, as a share of the limb's length.

It also warns, naming the frames and the script's keys either side, when:

- a wrist or ankle is more than 45 degrees from any such hold;
- an elbow or knee folds more than 150 degrees;
- a knee bends backwards;
- an elbow points into the body;
- a limb is all but straight (98% of its length or more, and straighter than the own clips
  hold it);
- a limb's bones are more than 3% longer or shorter than the own clips make them;
- the flesh of an upper arm, forearm, thigh or shin moves more than 3 cm nearer to or
  further from its bone than it is bound, past what the own clips do to it (a joint
  collapsing or bulging);
- the posed mesh goes more than 1 cm below the ground anywhere but the feet (a knee, a hand
  or the head through the floor), named by the bone the flesh hangs on, deepest first. The
  feet have their own line: how low they go.

On each key it also prints where the hips, head, hands and feet are, and how low and high
the posed mesh goes, with the bone the lowest point hangs on. A key with the word `picture`
is drawn, front and side with the ground as a red line, as `<database>_<clip>_frame<n>.png`
beside the output.

`look <mesh.skin> <animation> <out folder>` does the same for any clip, without writing
one: measurements and a picture of chosen frames (`--frames 0,10,20`; five spread over the
clip by default), then the read-out above for the whole clip. `--clip` names a clip of a
database, and `--own-clips` gives the clips to measure against.

These are warnings; the clip is still written as the script asks. One thing is changed at
each key: a hand or foot placed past its limb's length is brought in to that length, along
the line from where the shoulder or hip is in that key. The output names the key, and the
place then stays where the key put it whatever the body does. A hand placed past 97% of the
arm's length is warned of at its key: the elbow is all but straight there and snaps as the
body moves.

`export-glb` also takes a single-clip file (`.caf`) as its animation, to view a skeleton's
own clips, including those `author --standalone` writes.

### Swapping, adding and pruning parts

`parts <mesh.skin>` lists a skinned mesh's parts. For each sub-material and each of the
largest connected pieces, it gives the vertices, triangles, box and the bones they mostly
hang on. `parts <mesh.skin> <plan.txt> <out.skin>` changes the mesh as the plan says and
writes the result with its `.skinm`.

```text
# notes start with #; paths are taken from the plan's folder, quoted when they hold spaces
material <file.mtl>                          the mesh's material file, when it is not found
prune <choice>                               take the chosen triangles away
add <other.skin> [<choice>] [in place]       add the chosen part of another mesh (all of it
                                             without a choice)
swap <choice> with <other.skin> [<choice>] [in place]   prune, then add
chain <choice> on <bone> [bones <n>] [name <prefix>]    a chain of bones along each strand
skeleton <file.chr>                          also write a copy of this skeleton file with
                                             the bones the mesh gained
```

A choice is one of the following, or several joined with `and`:

- `all`;
- `material <name or number>`;
- `bone <name>`: triangles whose corners all hang mostly on that bone or a bone under it;
- `box <x0> <y0> <z0> <x1> <y1> <z1>`: triangles whose middle is in the box, in metres;
- `piece <number>`: a connected piece, numbered as the list shows them.

An added part keeps its skinning:

- **Bones.** Each bone it hangs on is found in this mesh's skeleton by name. A bone the
  skeleton lacks is added under the nearest bone above it that the skeleton has.
- **Placement.** The part is carried from where its own skeleton holds those bones to where
  this skeleton holds them, so a mouth lands in this head's mouth. `in place` leaves it
  where it was.
- **Materials.** Its sub-materials are found in this mesh's material file by name. Any that
  are missing are added to a copy of that file, written beside the output and named after
  it.
- **Vertex alpha.** A vertex whose alpha carried its sub-material's number keeps that rule
  under its new number.

Example: a mesh baked from a posed model has an inner mouth that does not move, and
another character's head has one hanging on `Jaw`. List the mesh to find its mouth
(`parts baked.skin`), then:

```text
swap material mouth_m with "../other/head_mouth.skin"
```

The output names the bones it added. Clips move those bones only when the character gives
the game the same bones, as a head's own skeleton does when the character definition joins
it. A warning says when an added part lands where the mesh already has corners, a sign it
was added twice: a `bone` choice takes the bones under it too, and in a face's skeleton
`Jaw` often hangs under `Face`. The written mesh has no lower detail levels and no blend shapes.

#### Strands: braids, locks and cables that swing

`chain <choice> on <bone>` puts a chain of bones along each strand of the chosen
triangles, hung from the bone named (usually `Head`), and hangs the strand on it:

- **Strands and beads.** A strand is a connected piece at least half as large as the
  largest chosen. Smaller pieces (beads, rings) go with the strand whose middle line passes
  nearest, at that place along it.
- **Joints.** A chain runs from the strand's corner nearest the bone to its farthest. Its
  joints sit on the strand's middle line, at even steps measured along the mesh, so a
  curved braid keeps its curve. `bones <n>` sets how many bones each strand gets: 12 by
  default, enough for a long braid to bend smoothly out of the scalp.
- **Weights.** Each vertex is shared between the two bones nearest it along the strand, so
  the strand bends smoothly at every joint. The first half bone shares with the bone it
  hangs from.
- **Bone axes.** Each bone's x axis runs along the strand and its y axis across the body,
  as the pendulum hinge below wants them.
- **Names.** Bones are named `<prefix><strand>_<nn>` (`Strand1_00` by default; `name Braid`
  gives `Braid1_00`).

The game moves only the bones its skeleton file has, so add a `skeleton <file.chr>` line.
It writes `<output>_skeleton.chr`, a copy of that file with the new bones under their
parents and its other chunks as they were.

To make them swing, give `character-definition` the copied skeleton and `--pendulum
<prefix>`. Each bone whose name begins with the prefix gets a pendulum attachment set by its
place along its chain:

- a hinged swing (type 2) with its normal turned 90 degrees onto the bone's y axis, so each
  strand swings front to back in its own plane and does not wrap round the head;
- 60 frames a second and a redirect of 1;
- a swing of 60 degrees at the root and of 180 degrees split three ways further along;
- damping from 12 at the root to 8 at the tip, with no stiffness, so the strand follows
  its weight;
- each bone's length as its simulation axis.

These settings were found by testing in a client.

#### Collision for swinging strands

`--proxies <bone>[;<bone>]` with `character-definition` puts a collision proxy on each bone
named. A proxy is a rounded box, fitted to the flesh of the definition's skinned meshes
(read under the out folder) that hangs mostly on that bone:

- it runs along the flesh's own axes, from the 2nd to the 98th share of it on each;
- it is rounded by up to 4 cm, with 1 cm added all round.

A bone with too little flesh gets no proxy, and the output says so.

The pendulum bones then collide with every proxy. Each bone is a capsule along its length.
Its radius is the thickness of its own strand round it (the 90th share of its vertices'
distances), thinned to keep 5 mm clear of the nearest proxy at rest. The first bone of
each chain sits in the scalp and does not collide.

The engine skips a proxy for any bone whose joint starts within the two radii and a
millimetre of it, and that bone is then never pushed out of it. A check after writing
reports:

- each strand bone that starts that near a proxy;
- each strand bone that overlaps a proxy at rest, so that it is pushed every frame;
- how many body vertices within a strand's reach (as far from its root as the chain is
  long) lie more than 1 cm outside every proxy, how far out the worst is, and the bone it
  hangs on. A strand can pass into the body there; name that bone too.

### Putting a posed statue on a skeleton

A static mesh baked from a posed character (a statue) has no bones. Parts of it were often
made from skinned meshes that exist on their own, such as a body, a head or an undersuit,
vertex for vertex. Posing moves vertices but never their texture coordinates.
`rig <posed model> <plan.txt> <out.glb>` uses those parts to put the whole statue on a
skeleton. The model is a `.glb` or `.obj`; `export-glb` makes a `.glb` of a stored mesh.

```text
skeleton <file.chr>                              the skeleton to put the statue on
match <material> with <mesh.skin> [<its material>]   a part made from that skinned mesh
```

- **Matching.** Each matched part is paired with its skinned mesh vertex for vertex, by the
  texture coordinates of each triangle's corners. A mirrored or repeated island is settled
  by which candidate keeps the edge lengths to the vertices around it. A part with under
  95% of its vertices paired is not used. The output gives how much matched edges changed
  length, since a pose bends the mesh at its joints.
- **The pose.** Each bone's posed place and turn is fitted to the matched vertices that hang
  on it, weighted by how much they hang on it, then refined in rounds. A bone needs at
  least 12 such vertices. A bone that lands more than 3 cm off its rest distance from its
  parent's joint is not trusted. Such bones, and bones with no matched vertices, keep
  their rest place under their parent, and the output names them. The output also gives
  how far the matched vertices land from the statue with the fitted bones.
- **Weights.** A matched vertex takes its skinned mesh's weights, mapped onto the skeleton
  by bone name (or to the nearest bone above that it has). Any other vertex, such as
  armour or hair, blends the weights of the six nearest matched vertices by distance, and
  is smoothed along the mesh four times.
- **Back to rest.** Every vertex is carried back from the pose to the skeleton's rest
  through the blend of its bones. A matched vertex whose bones rest where the skeleton
  has them takes its skinned mesh's own place exactly.

The result is a skinned `.glb` on the whole skeleton, with the statue's materials and
pictures. Convert it as any other.

### Helper nodes on a model

A carryable model has helper nodes the game finds by name, such as grip points
(`grip_right_1`, `grip_left_1`) where hands take hold. `helpers <model.cgf>` lists a static
mesh's helpers. `helpers <model.cgf> <list.txt> <out.cgf>` adds, replaces or takes them
away as the list says, and copies the `.cgfm` beside the output:

```text
<name> <x> <y> <z> [<forward> <right> <left turn>]   at a place in the model, turned
<name> from <other.cgf> [<its name>]                 placed as another model has it
-<name>                                              take it away
```

A helper hangs on the model's first node and is laid out as the game's own helpers are.

### Checking a skeleton against its meshes

A skeleton file can rest some bones (helper bones, typically) at other places under their
parents than its meshes were bound to them. The game's own clips key those bones on every
frame, so this never shows there. Any other clip leaves them where the file rests them, and
forearms and shoulders bend out of shape. `check-skeleton <skeleton.chr> <out.chr>
<mesh.skin>... [--own-clips <folder>]` does two things:

- It lists each such bone, worst first, with how far away it rests and how much it is
  turned, and whether the own clips key it.
- It writes a copy of the skeleton file with those bones resting where the meshes are
  bound. Use the copy as the character's skeleton for clips made elsewhere.

### Armour without a body under it

Armour or clothing made to be worn has gaps at the neck, the armpits and the sides of the
chest, and through them the sky shows where a body should be. Converting a skinned model
looks from each bone that carries flesh in 256 directions. A direction that leaves every
triangle, running square to the bone, is a gap; the open ends of a sleeve or a collar run
along the bone and do not count. When a quarter or more of the bones are seen through
gaps, a warning lists the worst, with the share of directions and which way they face. A
whole body shows a few at its ends (heels, eyelids), well under that.

- `--body <body.skin>` with `convert` puts a body under the model. The body is joined to the
  model's mesh, each vertex carried from where the body's skeleton holds its bones to where
  the model's holds them. A skin lists only the bones it hangs on, so the body may bring
  bones the model does not use. With `--skeleton` named, those bones are taken from that
  file and a bone it lacks is refused (`reshape` puts a body made for another skeleton on
  it). Without one, they keep the body's own places, with a warning. When the body has to
  be carried more than 2 cm, the warning names `check-skeleton`, because the two skeletons
  disagree. The body's material file gives its sub-materials, after any `--materials`. The
  body is joined before `--height`, so the enlarged set has it too.
- `3dtocgf see-through <mesh.skin>...` checks skinned meshes worn together, those after the
  first carried onto its skeleton by bone names. It prints how many bones were looked from
  and each one seen through gaps.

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
- **Materials from source material files.** `--materials "<a.mtl>;<b.mtl>"` with
  `convert` takes each material, by name and case aside, from the first source material
  file that has a sub-material of that name, with all its textures and settings, and
  keeps the mesh's material order. A name no source has is written as made from the model,
  with a warning. A source file that cannot be read stops the run before anything is
  written. `3dtocgf material-from <mesh> <out.mtl> <source.mtl>...` does the same for a
  mesh (`.skin` or `.cgf`) already written, going by its own material file's names and
  order, and lists where each one came from. `export-glb` keeps a stored mesh's material
  names, so a mesh exported, edited and converted back keeps its names too.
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
