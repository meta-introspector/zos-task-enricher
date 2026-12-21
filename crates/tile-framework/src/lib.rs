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

pub mod actionqueue;
pub mod debug;
pub mod git;
pub mod interp;
pub mod layout;
pub mod rebuild;
pub mod shmem;
pub mod taskenrich;

pub use actionqueue::{
    ActionRequest, enqueue, execute_action, find_result_by_post, list_requests, queue_dir,
    read_result, save_result, list_results,
};
pub use git::{GitRef, connect_post_to_commit, git_commit, latest_commit};
pub use interp::{Lang, eval_inline};
pub use layout::{Layout, LayoutConfig, load_layout, save_layout};
pub use rebuild::{
    rebuild_evals, rebuild_missing, rebuild_mounts, rehost_system,
    sha256_hex, spool_text_body, verify_post_plugins, zos_server_dir,
};
pub use shmem::{ShmemObject, VersionTree, shmem_edit, shmem_version};
pub use taskenrich::{
    DocumentOptions, EnrichOptions, TaskInfo, create_post_task, default_enricher,
    default_tasks_dir, document_task, list_tasks, resolve_enrich_dir, resolve_focus,
    run_enrich, validate_phases,
};
