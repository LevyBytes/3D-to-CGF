# 3D to CGF

![3D to CGF: converts OBJ, glTF and .blend models to CGF](.github/readme-banner.png)

3D to CGF converts 3D models into `#ivo` CGF containers and checks the files it writes. It
reads Wavefront OBJ, binary glTF and Blender `.blend` files (without Blender installed) and
writes static meshes (`.cgf`), skinned meshes (`.skin`), skeletons (`.chr`), animation
databases (`.dba`), textures (`.dds`) and material files. Every file it writes is read back
and compared with its source.

<p align="center"><img src=".github/readme-example.png" width="900" alt="The 3D to CGF window comparing Master Chief: the Master Chief Mark VI collection of a .blend file on the left and the converted .skin on the right, each with 39,251 vertices and 54,669 triangles"></p>

<p align="center"><em>Halo Infinite © Microsoft Corporation. This screenshot was created under Microsoft's "<a href="https://www.xbox.com/en-US/developers/rules">Game Content Usage Rules</a>" using assets from Halo Infinite, and it is not endorsed by or affiliated with Microsoft.</em></p>

## Features

- **Conversion:** static and skinned meshes with their materials, textures, vertex colours
  and animation, with Blender shader nodes baked to textures.
- **Retargeting:** moves a skinned model and its animation onto another skeleton, even one
  with different bone names, proportions or rest pose.
- **Animation:** fits clips to a mesh's feet, scales them to a new height, and writes clips
  from a short script of key poses.
- **Mesh editing:** swaps, adds and prunes parts of skinned meshes; adds hair and braid bone
  chains with pendulum physics and collision; and rigs a posed statue onto a skeleton.
- **Checking:** inspects any container and round-trips a folder of files, then reports how
  many are byte-identical.
- **A comparison window:** shows the source and the converted model side by side, with
  their animation playing in step.
- **MCP server:** every command is also a Model Context Protocol tool, and an assistant can
  drive the window while you watch.

## Download

The [latest release](https://github.com/LevyBytes/3D-to-CGF/releases/latest) has one portable
program for each system; nothing is installed.

- **Windows (64-bit):** `3dtocgf.exe`
- **Linux (64-bit x86):** the `.AppImage`. Make it executable with `chmod +x`. If it says it
  cannot mount itself, install FUSE (`fuse3` on Ubuntu) or run it with
  `--appimage-extract-and-run`.

Releases are immutable. To check a download against its release, run
`gh release verify-asset <tag> <file> -R LevyBytes/3D-to-CGF`.

## Quick start

```text
3dtocgf                                        open the window
3dtocgf convert model.glb out/                 convert a model
3dtocgf list scene.blend                       list a .blend file's collections
3dtocgf convert scene.blend out/ --collection "Hero"
3dtocgf inspect mesh.cgf                       print a file's structure
3dtocgf round-trip folder/                     check a folder of files
3dtocgf help                                   list every command
3dtocgf mcp                                    serve the commands over MCP
```

## Building

The program needs Rust 1.85 or newer, and Node.js for the window's page.

```text
cd app && npm install && npm run build && cd ..
cargo build --release -p threedimensionstocgf-app --features custom-protocol
```

The result is `target/release/3dtocgf.exe`. To build the Linux AppImage, run
`cargo tauri build --bundles appimage --features custom-protocol` from `app/src-tauri` on
Ubuntu 22.04 (WSL works). Run the tests with `cargo test`.

## Status

This is early work. The files 3D to CGF writes match the formats as far as reading them
back can show, but whether a program that loads these formats accepts them is not yet
verified. No lower detail levels or collision chunks are written yet.

## Contributing

Pull requests are accepted only from approved contributors; see
[CONTRIBUTING.md](.github/CONTRIBUTING.md). To report a security problem privately, see
[SECURITY.md](SECURITY.md).

## Licence

Apache-2.0; see [LICENSE](LICENSE) and [NOTICE](NOTICE). The third-party licences are in
[THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt), and the program prints them all with
`3dtocgf notices`.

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
