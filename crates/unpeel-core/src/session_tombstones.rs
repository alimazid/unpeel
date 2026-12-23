//! Fork-only (#100, ADR 0020): what a removed Session leaves behind. Removing
//! a Session deletes its folder, and with it the Worker marker that names its
//! Router, so afterwards nothing tells "removed" from "never existed". Every
//! removal of a Session with a creator (`spawned_by`) or a Worker marker
//! first writes a tombstone to one ledger in the workspace home,
//! `<UNPEEL_HOME>/session-tombstones.json`, kept 7 days and at most 1,000
//! entries. `sessions close` (and the Router's `stop`) of a Session its
//! caller owned then succeeds with a note instead of "Unknown session id":
//! the Router owns by `router_id` (the marker it had; it follows a Router
//! Resume, as markers do), anyone else by `spawned_by`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Who removed a Session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemovedBy {
    /// The user: the Controller's Remove (the app, the phone) or `unpeel rm`.
    User,
    /// The Host removing a stopped Session on its own: the retention sweep,
    /// or an exited App companion replaced when its App is opened again.
    Cleanup,
    /// An agent's `sessions close`.
    Close,
}

/// One removed Session and who it belonged to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tombstone {
    pub session_id: String,
    /// The manifest's `spawned_by`: the Session that created it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawned_by: Option<String>,
    /// The Worker marker's `router_id`, when it was a Worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_id: Option<String>,
    /// Unix ms.
    pub removed_at: u64,
    pub removed_by: RemovedBy,
}

/// The file as stored: an object, so later keys can join it.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Document {
    #[serde(default)]
    tombstones: Vec<Tombstone>,
}

/// The ledger file: the workspace's (`home`), or an explicit path in tests.
#[derive(Debug, Clone)]
pub struct Ledger {
    path: PathBuf,
}

/// How long a tombstone answers for its Session.
const KEEP_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// Most tombstones kept; the oldest go first.
const MAX_TOMBSTONES: usize = 1_000;

impl Ledger {
    pub fn home() -> Self {
        Self::at(crate::app_paths::unpeel_home().join("session-tombstones.json"))
    }

    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// The tombstone of `session_id`, unless it is older than 7 days.
    pub fn find(&self, session_id: &str, now_ms: u64) -> Option<Tombstone> {
        self.load()
            .tombstones
            .into_iter()
            .find(|tombstone| tombstone.session_id == session_id && tombstone.kept_at(now_ms))
    }

    /// Record one removal, replacing any earlier tombstone of the same
    /// Session.
    pub fn record(&self, tombstone: Tombstone, now_ms: u64) -> Result<(), String> {
        let replaced = tombstone.session_id.clone();
        self.edit(now_ms, |earlier| {
            earlier
                .into_iter()
                .filter(|known| known.session_id != replaced)
                .chain(std::iter::once(tombstone))
                .collect()
        })
    }

    /// The Router `old_id` was resumed as `new_id`: its removed Workers'
    /// tombstones follow it, as its Worker markers do. A creator never
    /// follows (a resumed caller loses removal rights, upstream's rule).
    /// `true` when a tombstone named `old_id`; otherwise nothing is written.
    pub fn follow_router(&self, old_id: &str, new_id: &str, now_ms: u64) -> Result<bool, String> {
        let names_old = |tombstone: &Tombstone| tombstone.router_id.as_deref() == Some(old_id);
        if !self.load().tombstones.iter().any(names_old) {
            return Ok(false);
        }
        self.edit(now_ms, |earlier| {
            earlier
                .into_iter()
                .map(|tombstone| {
                    if names_old(&tombstone) {
                        Tombstone {
                            router_id: Some(new_id.to_owned()),
                            ..tombstone
                        }
                    } else {
                        tombstone
                    }
                })
                .collect()
        })?;
        Ok(true)
    }

    /// Load → change → prune (past 7 days, then the oldest past 1,000) →
    /// save, under `<file>.lock`.
    fn edit(
        &self,
        now_ms: u64,
        change: impl FnOnce(Vec<Tombstone>) -> Vec<Tombstone>,
    ) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
        let _lock = crate::app_state::lock_exclusive(&self.path)?;
        let mut kept: Vec<Tombstone> = change(self.load().tombstones)
            .into_iter()
            .filter(|known| known.kept_at(now_ms))
            .collect();
        kept.sort_by_key(|known| known.removed_at);
        let document = Document {
            tombstones: kept.split_off(kept.len().saturating_sub(MAX_TOMBSTONES)),
        };
        let body = serde_json::to_string_pretty(&document).map_err(|error| error.to_string())?;
        crate::hook_assets::write_file_atomic(&self.path, &body, "session tombstones")
    }

    /// The stored ledger. Missing or unreadable reads as empty: a tombstone
    /// only ever turns an error into a success, so losing one costs nothing
    /// more than the "Unknown session id" there was before. An unreadable
    /// file is logged, since the next write replaces it.
    fn load(&self) -> Document {
        let Ok(raw) = std::fs::read(&self.path) else {
            return Document::default();
        };
        serde_json::from_slice(&raw).unwrap_or_else(|error| {
            log::warn!("unreadable {}, read as empty: {error}", self.path.display());
            Document::default()
        })
    }
}

impl Tombstone {
    fn kept_at(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.removed_at) <= KEEP_MS
    }

    /// `Session <id> was already removed (by the user, 2026-12-23 14:05);
    /// nothing to <verb>.`
    pub fn already_removed(&self, verb: &str) -> String {
        let by = match self.removed_by {
            RemovedBy::User => "by the user",
            RemovedBy::Cleanup => "by the Host's stopped-Session cleanup",
            RemovedBy::Close => "by a sessions close",
        };
        format!(
            "Session {} was already removed ({by}, {}); nothing to {verb}.",
            self.session_id,
            local_time(self.removed_at)
        )
    }
}

/// `YYYY-MM-DD HH:MM` in the Host's time zone.
fn local_time(unix_ms: u64) -> String {
    let seconds = (unix_ms / 1000) as libc::time_t;
    // SAFETY: `tm` is plain data that `localtime_r` fills in; both pointers
    // are valid for the call, and the reentrant form keeps no shared state.
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&seconds, &mut local) }.is_null() {
        return format!("unix time {seconds}");
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        local.tm_year + 1900,
        local.tm_mon + 1,
        local.tm_mday,
        local.tm_hour,
        local.tm_min
    )
}

/// The tombstone a removal leaves: only for a Session with a creator or a
/// Router, the only two owners a `close` or `stop` can name.
pub(crate) fn tombstone_for(
    session_id: &str,
    spawned_by: Option<&str>,
    router_id: Option<&str>,
    removed_by: RemovedBy,
    now_ms: u64,
) -> Option<Tombstone> {
    (spawned_by.is_some() || router_id.is_some()).then(|| Tombstone {
        session_id: session_id.to_owned(),
        spawned_by: spawned_by.map(str::to_owned),
        router_id: router_id.map(str::to_owned),
        removed_at: now_ms,
        removed_by,
    })
}

/// From a removal, under the Session's lifecycle lock and before its files
/// go (the Worker marker is one of them): leave its tombstone. The
/// removal's own Lifecycle announcement on the state bus covers the write.
/// A failure is logged and never fails the removal.
pub(crate) fn leave(session_id: &str, removed_by: RemovedBy) {
    let spawned_by = crate::session_host::load_manifest(session_id)
        .and_then(|manifest| manifest.session.spawned_by);
    let router_id =
        crate::supervision::read_worker_marker(session_id).map(|marker| marker.router_id);
    let now_ms = crate::supervision::now_ms();
    let Some(tombstone) = tombstone_for(
        session_id,
        spawned_by.as_deref(),
        router_id.as_deref(),
        removed_by,
        now_ms,
    ) else {
        return;
    };
    if let Err(error) = Ledger::home().record(tombstone, now_ms) {
        log::warn!("tombstone for removed session {session_id}: {error}");
    }
}

#[cfg(test)]
mod tests;
