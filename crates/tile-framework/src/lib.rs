//! A reusable tile/server framework.
//!
//! This crate is the common dependency for every tile and server in this
//! workspace: tile-core, tile-server, zos-plugin, and the plugin transports.
//! It carries the pieces that were previously duplicated or missing:
//!
//! * debug logging (`debug_log!`) to every tile render and page request;
//! * page layouts as editable configurations of the tiles;
//! * shmem storage for objects, each with a version tree;
//! * git integration, connecting posts/pastes to their commits.
//! * inlined-code interpreters (Prolog, Lisp, JS subset) for tile fragments.

pub mod debug;
pub mod git;
pub mod interp;
pub mod layout;
pub mod shmem;

pub use git::{GitRef, connect_post_to_commit, git_commit, latest_commit};
pub use interp::{Lang, eval_inline};
pub use layout::{Layout, LayoutConfig, load_layout, save_layout};
pub use shmem::{ShmemObject, VersionTree, shmem_edit, shmem_version};
