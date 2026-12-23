//! Unpeel session backend.
//!
//! Everything here is frontend-agnostic: it is consumed by the standalone
//! `unpeel-host` binary (session host + Unpeel Sessions MCP) that the native
//! Swift app (`clients/native`) spawns. No GUI/Tauri dependency may be added to
//! this crate — keeping it that way is what lets the host run headless.

// The unified MCP tool definitions are large `json!` literals, one per domain.
#![recursion_limit = "256"]

#[cfg(feature = "native-host")]
pub mod activity_log;
#[cfg(feature = "native-host")]
pub mod agent_readiness;
// Fork-only (#61)
#[cfg(feature = "native-host")]
pub mod agent_send;
#[cfg(feature = "native-host")]
pub mod app_installer;
#[cfg(feature = "native-host")]
pub mod app_open;
#[cfg(feature = "native-host")]
pub mod app_paths;
#[cfg(feature = "native-host")]
pub mod app_presentations;
#[cfg(feature = "controller-core")]
pub mod app_resources;
#[cfg(feature = "native-host")]
pub mod app_runtime;
#[cfg(feature = "native-host")]
pub mod app_state;
#[cfg(feature = "native-host")]
pub mod apps_mcp;
#[cfg(feature = "native-host")]
pub mod browser_engine;
#[cfg(feature = "native-host")]
pub mod browser_mcp;
#[cfg(feature = "native-host")]
pub mod controller_api;
#[cfg(feature = "native-host")]
pub mod controller_host;
// Fork-only: Scheduled Tasks.
#[cfg(feature = "controller-core")]
pub mod controller_protocol;
#[cfg(feature = "native-host")]
pub mod controller_schedules;
#[cfg(feature = "native-host")]
pub mod desktop_session;
#[cfg(feature = "native-host")]
pub mod direct_connection;
#[cfg(feature = "controller-core")]
pub mod direct_path;
#[cfg(feature = "native-host")]
pub mod direct_path_client;
#[cfg(feature = "native-host")]
pub mod direct_path_punch;
#[cfg(feature = "native-host")]
pub mod first_run;
#[cfg(feature = "native-host")]
mod ghostty_vt;
// Fork-only (#59)
#[cfg(feature = "native-host")]
pub mod git_head;
#[cfg(feature = "native-host")]
#[path = "../../../runtimes/github/adapter/git_settings.rs"]
pub mod git_settings;
#[cfg(feature = "native-host")]
pub mod hook_assets;
#[cfg(feature = "native-host")]
pub mod hook_cancellation;
#[cfg(feature = "native-host")]
mod host_command;
#[cfg(feature = "controller-core")]
pub mod host_connection;
#[cfg(feature = "native-host")]
pub mod host_name;
#[cfg(feature = "native-host")]
pub mod host_resources;
#[cfg(feature = "native-host")]
pub mod http_fetch;
#[cfg(feature = "native-host")]
pub mod initial_text;
#[cfg(feature = "native-host")]
pub mod integrations;
#[cfg(feature = "native-host")]
pub mod license;
// Fork-only: a request to this workspace's own Host worker.
#[cfg(feature = "native-host")]
mod local_host_call;
#[cfg(feature = "native-host")]
pub mod local_urls;
#[cfg(feature = "native-host")]
pub mod mcp_auth;
#[cfg(feature = "native-host")]
mod mcp_cancel;
#[cfg(feature = "native-host")]
pub mod mcp_gate;
#[cfg(feature = "native-host")]
pub mod mcp_host;
#[cfg(feature = "native-host")]
pub mod menu_prompt;
#[cfg(feature = "native-host")]
mod pane_context;
#[cfg(feature = "native-host")]
pub mod plugin_updates;
#[cfg(feature = "native-host")]
pub mod plugins;
/// Lexical guard that `controller-core` modules never reach into
/// `native-host` modules ungated (the portable build is otherwise only
/// exercised by `scripts/ci/check-portable-core.sh`).
#[cfg(all(test, feature = "controller-core"))]
mod portable_gating_tests;
#[cfg(feature = "native-host")]
pub mod program_status;
#[cfg(feature = "controller-core")]
#[cfg(feature = "native-host")]
pub mod pty_core;
#[cfg(feature = "native-host")]
pub mod schedule_store;
#[cfg(feature = "controller-core")]
pub mod schedules;
// Fork-only: Scheduled Tasks.
#[cfg(feature = "native-host")]
mod schedules_mcp;
#[cfg(feature = "native-host")]
pub mod screen_activity;
#[cfg(feature = "native-host")]
mod screen_read;

pub mod relay_connection;
#[cfg(feature = "native-host")]
pub mod relay_crypto;
#[cfg(feature = "native-host")]
pub mod relay_downlink;
#[cfg(feature = "native-host")]
pub mod relay_probe;
#[cfg(feature = "native-host")]
pub mod relay_uplink;
#[cfg(feature = "controller-core")]
pub mod relay_wire;
#[cfg(feature = "native-host")]
pub mod remote_attach;
#[cfg(feature = "native-host")]
pub mod remote_server;
/// The TLS stack behind the Host's pinned certificate. Re-exported so the
/// serving crates and their tests use this one rustls, never a second copy.
#[cfg(feature = "native-host")]
pub use rustls;
#[cfg(feature = "controller-core")]
pub mod remote_session_backend;
#[cfg(feature = "native-host")]
pub mod remote_stdio;
#[cfg(feature = "native-host")]
pub mod resume;
#[cfg(feature = "native-host")]
pub mod runtime_catalog;
#[cfg(feature = "native-host")]
pub mod runtime_observer;
#[cfg(feature = "native-host")]
pub mod session_artifacts;
#[cfg(feature = "native-host")]
pub mod session_host;
// Fork-only (#70, #71)
#[cfg(feature = "native-host")]
pub mod session_identity;
// Fork-only (the marker sits apart so `portable_gating_tests` reads the
// declaration).
#[cfg(feature = "native-host")]
pub mod session_inbox;
#[cfg(feature = "native-host")]
pub mod session_input;
#[cfg(feature = "native-host")]
pub mod session_ops;
// Fork-only (#100)
#[cfg(feature = "native-host")]
pub mod session_tombstones;
#[cfg(feature = "native-host")]
pub mod setup;
// Fork-only
#[cfg(feature = "native-host")]
pub mod skills_builtin;
#[cfg(feature = "native-host")]
pub mod skills_mcp;
#[cfg(feature = "native-host")]
pub mod ssh_connection;
#[cfg(feature = "native-host")]
pub mod state;
#[cfg(feature = "native-host")]
pub mod state_bus;
// Fork-only
#[cfg(feature = "native-host")]
pub mod supervision;
// Fork-only
#[cfg(feature = "native-host")]
pub mod supervision_groups;
// Fork-only
#[cfg(feature = "native-host")]
pub mod supervision_mcp;
// Fork-only
#[cfg(feature = "native-host")]
pub mod supervision_worktrees;
#[cfg(feature = "native-host")]
pub mod terminal_viewport;
/// Before `main`, points this test binary at a private `UNPEEL_HOME` and
/// guards that no test resolves the real `~/.unpeel`.
#[cfg(all(test, feature = "native-host"))]
mod test_home;
#[cfg(feature = "native-host")]
pub mod transcripts;
// Fork-only
#[cfg(feature = "native-host")]
pub mod typed_input;
// Fork-only
#[cfg(feature = "native-host")]
pub mod workspace_tools;
#[cfg(feature = "native-host")]
pub mod worktrees;
