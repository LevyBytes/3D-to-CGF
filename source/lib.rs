//! Reading, writing and checking `#ivo` mesh containers.
//!
//! The library makes no network calls and reads only the files it is given.

mod aes;
pub mod anim;
pub mod archive;
pub mod author;
mod bc7;
pub mod blend;
pub mod build;
pub mod bytes;
pub mod cli;
pub mod clip_image;
pub mod collide;
pub mod container;
pub mod crc;
pub mod dds;
pub mod encode;
pub mod examine;
pub mod follow;
pub mod footing;
pub mod geometry;
pub mod glb;
pub mod gltf;
pub mod jpeg;
pub mod json;
pub mod layers;
pub mod material;
pub mod mcp;
pub mod mesh;
pub mod names;
pub mod nodes;
pub mod obj;
pub mod pack;
pub mod parts;
pub mod png;
pub mod progress;
pub mod report;
pub mod reshape;
pub mod retarget;
pub mod rig;
pub mod sha256;
pub mod still;
pub mod shade;
pub mod skeleton;
pub mod tools;
pub mod xmlb;
pub mod zstd;

pub use bytes::Error;
