//! IPC commands (spec §9: strict allowlist, parameter validation, lock checks).
//!
//! * No generic shell/file/JS execution command exists.
//! * Every command except vault bootstrap requires the unlocked state.
//! * Only the main window and the app's dialog windows (`dlg-*`: Settings, Import, editors;
//!   local UI only) may manage data; detached terminal windows (label `term-*`) may only use
//!   terminal commands for the session they display, SFTP windows only their SFTP session.
//! * Responses never contain secrets: provider auth material is reduced to booleans.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::ipc::{Channel, InvokeBody, Request};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

use crate::discovery::{self, Special};
use crate::error::{AppError, AppResult};
use crate::model::*;
use crate::providers::{AuthInput, Candidate, ProviderAction, ProviderState};
use crate::secret::Sensitive;
use crate::ssh::connect::{self, ConnectEvent, ConnectRequest, ConnectResponse, Ctx};
use crate::ssh::{SessionInfo, TermEvent};
use crate::state::AppState;

type S<'a> = State<'a, Arc<AppState>>;

const MAIN: &str = "main";
/// Label prefix of the app's dialog windows.
pub(crate) const DLG: &str = "dlg-";

fn main_only(w: &WebviewWindow) -> AppResult<()> {
    if w.label() == MAIN {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Windows that manage app data: the main window and the app's own dialog windows (label
/// `dlg-*`: Settings, Import, editors). Those show local UI only, never remote content, unlike
/// terminal and SFTP windows, which stay restricted to their own session.
fn data_window(w: &WebviewWindow) -> AppResult<()> {
    if w.label() == MAIN || w.label().starts_with(DLG) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Main window, or the detached window that owns this session.
fn session_window_ok(st: &AppState, w: &WebviewWindow, session_id: &str) -> AppResult<()> {
    if w.label() == MAIN {
        return Ok(());
    }
    let map = st.detached.lock().unwrap_or_else(|e| e.into_inner());
    if map.get(w.label()).is_some_and(|s| s == session_id) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

fn clean_name(s: &str, what: &str) -> AppResult<String> {
    let t = s.trim();
    if t.is_empty() || t.chars().count() > 120 || t.chars().any(|c| c.is_control()) {
        return Err(AppError::invalid(format!("Invalid {what}.")));
    }
    Ok(t.to_string())
}

fn opt_name(s: Option<String>, what: &str) -> AppResult<Option<String>> {
    match s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty()) {
        Some(x) => clean_name(&x, what).map(Some),
        None => Ok(None),
    }
}

// One file per group of commands; they share the helpers above.
mod unlock;
mod view;
mod contexts;
mod live;
mod hosts;
mod search;
mod managers;
mod profiles;
mod sessions;
mod windows;
mod separate;
mod dialogs;
mod send_password;
mod assistants;
mod files;
mod tunnels;

pub use unlock::*;
pub use view::*;
pub use contexts::*;
pub use live::*;
pub use hosts::*;
pub use search::*;
pub use managers::*;
pub use profiles::*;
pub use sessions::*;
pub use windows::*;
pub use separate::*;
pub use dialogs::*;
pub use send_password::*;
pub use assistants::*;
pub use files::*;
pub use tunnels::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_context_used_by_a_manual_connection_is_not_deleted() {
        let mut s: crate::model::State = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "contexts": [{"id": "c1", "name": "Client", "allowed_providers": ["kp"]}, {"id": "c2", "name": "Empty"}],
            "profiles": [{"id": "p1", "name": "P", "context_id": "c1", "address": "10.0.0.1", "port": 22, "username": "u",
                          "auth": {"type": "ask_password"}, "sudo": {"enabled": false}}]
        }))
        .unwrap();
        let e = super::contexts::delete_context(&mut s, "c1").unwrap_err();
        assert!(e.to_string().contains("\"P\" uses this context"), "{e}");
        assert_eq!(s.contexts.len(), 2, "kept (its limits still apply to the connection)");
        super::contexts::delete_context(&mut s, "c2").unwrap();
        assert_eq!(s.contexts.len(), 1);
    }

    #[test]
    fn a_backup_says_what_it_would_change_here() {
        use super::unlock::backup_review;
        let state = |v: serde_json::Value| serde_json::from_value::<crate::model::State>(v).unwrap();
        let key = |k: &str| serde_json::json!({"scope": "manual", "host": "10.0.0.1", "port": 22, "algorithm": "ssh-ed25519", "fingerprint": format!("SHA256:{k}"), "public_key": k, "added_at": 0});
        let cur = state(serde_json::json!({
            "schema_version": 1,
            "providers": [{"id": "bw", "kind": "bitwarden", "name": "BW", "enabled": true, "server_url": "https://vault.example"}],
            "known_hosts": [key("aaa")],
            "ai_clients": [{"id": "a", "name": "Claude", "kind": "claude_code"}],
            "profiles": [{"id": "p1", "name": "P", "context_id": null, "address": "10.0.0.1", "port": 22, "username": "u", "auth": {"type": "ask_password"}, "sudo": {"enabled": false}}]
        }));
        assert!(backup_review(&cur, &cur.clone()).is_empty(), "the same data: nothing to look at");
        let mut new = cur.clone();
        new.providers[0].cli_path = Some("/tmp/x/bw\n".into());
        new.known_hosts = vec![serde_json::from_value(key("bbb")).unwrap()];
        new.profiles[0].ai.insert("a".into(), AiConfig { access: AiAccess::Free, ..Default::default() });
        new.settings.auto_lock_minutes = 1440;
        let r = backup_review(&cur, &new);
        assert_eq!(r.len(), 4, "{r:?}");
        for (line, want) in r.iter().zip(["program /tmp/x/bw", "Another server key for 10.0.0.1:22 (SHA256:bbb)", "\u{201c}Claude\u{201d}: allowed more than now on 1", "after 1440 minutes"]) {
            assert!(line.contains(want) && !line.contains('\n'), "{line}");
        }
    }

    #[test]
    fn assistants_settings_do_not_follow_a_connection_to_another_server() {
        use super::profiles::{only_forbidden, same_server};
        let p: Profile = serde_json::from_value(serde_json::json!({
            "id": "p1", "name": "P", "context_id": "c1", "address": "web01.example.test", "port": 22, "username": "u",
            "auth": {"type": "ask_password"}, "sudo": {"enabled": false},
            "ai": {"a": {"access": "free", "tab": "read", "root": true}, "b": {"access": "forbidden", "tab": "none"}, "c": {"access": "ask", "tab": "read"}}
        }))
        .unwrap();
        assert_eq!(only_forbidden(&p.ai).keys().collect::<Vec<_>>(), ["b"]);
        assert!(same_server(&p, &Profile { username: "x".into(), address: "WEB01.example.test".into(), ..p.clone() }));
        for other in [Profile { address: "web02".into(), ..p.clone() }, Profile { port: 2222, ..p.clone() }, Profile { context_id: None, ..p.clone() }] {
            assert!(!same_server(&p, &other));
        }
    }

    #[test]
    fn remembering_an_entry_changes_only_the_login() {
        let mut s: crate::model::State = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "providers": [{"id": "kp", "kind": "keepassxc", "name": "KP", "enabled": true, "config": {}}],
            "inventories": [{"id": "l1", "context_id": "c1", "name": "L", "sources": [], "created_at": 0, "updated_at": 0}],
            "contexts": [{"id": "c1", "name": "C"}],
            "profiles": [{"id": "p1", "name": "P", "context_id": "c1", "list_id": "l1", "address": "10.0.0.1", "port": 22, "username": "u",
                          "auth": {"type": "search"}, "sudo": {"enabled": true, "source": {"type": "same_password"}}}]
        }))
        .unwrap();
        let r = CredentialRef { provider_id: "kp".into(), credential_ref: "e1".into() };
        super::profiles::remember_entry(&mut s, "p1", r.clone(), false).unwrap();
        let p = &s.profiles[0];
        assert!(matches!(&p.auth, ProfileAuth::ProviderRef { credential_ref, .. } if credential_ref == "e1"));
        assert_eq!(p.list_id.as_deref(), Some("l1"), "list kept");
        assert!(p.sudo.enabled, "sudo kept");
        // A key's passphrase entry only for a key login.
        assert!(super::profiles::remember_entry(&mut s, "p1", r.clone(), true).is_err());
        // Not an allowed manager: refused.
        let other = CredentialRef { provider_id: "nope".into(), credential_ref: "e1".into() };
        assert!(super::profiles::remember_entry(&mut s, "p1", other, false).is_err());
    }

    #[test]
    fn the_copy_saved_in_both_places_stays_with_its_account() {
        let prof = |user: &str, port: u16, auth: serde_json::Value| -> Profile {
            serde_json::from_value(serde_json::json!({"id": "p1", "name": "P", "address": "10.0.0.1", "port": port, "username": user, "auth": auth})).unwrap()
        };
        let entry = |r: &str| serde_json::json!({"type": "provider_ref", "provider_id": "kp", "credential_ref": r});
        let both = prof("u", 22, entry("e1"));
        assert!(both.keeps_saved_password(&prof("u", 22, entry("e1"))), "any other change of the connection");
        assert!(both.keeps_saved_password(&prof("u", 22, entry("e2"))), "another entry, same user name");
        assert!(!both.keeps_saved_password(&prof("u", 2222, entry("e1"))), "another server");
        assert!(!both.keeps_saved_password(&prof("root", 22, entry("e1"))), "another user");
        assert!(!both.keeps_saved_password(&prof("u", 22, serde_json::json!({"type": "ask_password"}))));
        // The entry gives the user name: another entry may be another account.
        assert!(!prof("", 22, entry("e1")).keeps_saved_password(&prof("", 22, entry("e2"))));
        // Choosing a manager for a connection that used only the saved password forgets it.
        assert!(!prof("u", 22, serde_json::json!({"type": "saved_password"})).keeps_saved_password(&both));
    }

    #[test]
    fn nothing_points_to_a_removed_password_manager() {
        let entry = |p: &str| serde_json::json!({"provider_id": p, "credential_ref": "e"});
        let sudo = |p: &str| serde_json::json!({"enabled": true, "source": {"type": "provider_ref", "provider_id": p, "credential_ref": "e"}});
        let prof = |id: &str, auth: serde_json::Value| serde_json::json!({"id": id, "name": id, "address": "10.0.0.1", "port": 22, "username": "u", "auth": auth, "sudo": sudo("kp")});
        let mut s: crate::model::State = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "contexts": [{"id": "c", "name": "C", "allowed_providers": ["kp", "bw"]}],
            "hosts": [
                {"id": "h1", "context_id": "c", "address": "10.0.0.1", "port": 22, "inventory_ids": [], "sudo": sudo("kp"),
                 "preferred_reference": entry("kp"), "login_key": {"type": "file", "path": "/k", "passphrase_ref": entry("kp")}},
                {"id": "h2", "context_id": "c", "address": "10.0.0.2", "port": 22, "inventory_ids": [], "sudo": sudo("bw"), "preferred_reference": entry("bw")}
            ],
            "profiles": [
                prof("p1", serde_json::json!({"type": "provider_ref", "provider_id": "kp", "credential_ref": "e"})),
                prof("p2", serde_json::json!({"type": "provider_ref", "provider_id": "kp", "credential_ref": "e"})),
                prof("p3", serde_json::json!({"type": "key_file", "path": "/k", "passphrase_ref": entry("kp"), "entry": entry("bw")})),
                prof("p4", serde_json::json!({"type": "agent", "fingerprint": null, "entry": entry("kp")}))
            ]
        }))
        .unwrap();
        s.profile_secrets.insert("p2".into(), ProfileSecret { password: "copy".into() });
        s.forget_provider("kp");
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("\"kp\""), "{json}");
        assert_eq!(s.profiles[0].auth, ProfileAuth::Search);
        assert_eq!(s.profiles[1].auth, ProfileAuth::SavedPassword, "saved in both places: the copy is used");
        assert!(matches!(&s.profiles[2].auth, ProfileAuth::KeyFile { passphrase_ref: None, entry: Some(e), .. } if e.provider_id == "bw"));
        assert!(s.hosts[0].sudo.enabled && s.hosts[0].sudo.source == SudoSource::SamePassword);
        assert!(matches!(&s.hosts[1].sudo.source, SudoSource::ProviderRef { provider_id, .. } if provider_id == "bw"));
        assert_eq!(s.contexts[0].allowed_providers.as_deref(), Some(&["bw".to_string()][..]));
    }

    #[test]
    fn the_entry_chosen_in_the_editor_is_the_one_connections_use() {
        let mut s: crate::model::State = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "contexts": [{"id": "c", "name": "C", "allowed_providers": ["bw"]}],
            "providers": [{"id": "bw", "kind": "bitwarden", "name": "BW", "enabled": true}, {"id": "kp", "kind": "keepassxc", "name": "KP", "enabled": true}],
            "hosts": [{"id": "h1", "context_id": "c", "address": "10.0.0.1", "port": 22, "inventory_ids": [], "entry_title": "old",
                       "associations": [{"provider_instance_id": "bw", "credential_ref": "a", "status": "confirmed", "last_verified_at": 5}]}]
        }))
        .unwrap();
        let patch = |v: serde_json::Value| serde_json::from_value::<super::hosts::HostPatch>(v).unwrap().entry;
        let base = |entry: serde_json::Value| serde_json::json!({"port": 22, "hostname": null, "label": null, "username": null, "entry": entry});
        assert!(patch(serde_json::json!({"port": 22, "hostname": null, "label": null, "username": null})).is_none(), "absent = keep");
        // Another entry than the one used before: its name goes with it.
        super::hosts::set_host_entry(&mut s, "h1", patch(base(serde_json::json!({"provider_id": "bw", "credential_ref": "b", "title": " web\u{7} root "}))).unwrap()).unwrap();
        let h = &s.hosts[0];
        assert_eq!(h.preferred_reference, Some(CredentialRef { provider_id: "bw".into(), credential_ref: "b".into() }));
        assert_eq!(h.entry_title.as_deref(), Some("web root"));
        assert_eq!(h.associations.iter().map(|a| (a.credential_ref.as_str(), a.status)).collect::<Vec<_>>(), [("a", AssociationStatus::Confirmed), ("b", AssociationStatus::Found)]);
        // A manager the context does not allow: refused, nothing changes.
        assert!(super::hosts::set_host_entry(&mut s, "h1", patch(base(serde_json::json!({"provider_id": "kp", "credential_ref": "x"}))).unwrap()).is_err());
        assert_eq!(s.hosts[0].preferred_reference.as_ref().unwrap().credential_ref, "b");
        // None: the next connection searches again; what was found stays known.
        super::hosts::set_host_entry(&mut s, "h1", patch(base(serde_json::Value::Null)).unwrap()).unwrap();
        assert!(s.hosts[0].preferred_reference.is_none() && s.hosts[0].associations.len() == 2);
    }

    #[test]
    fn an_editor_changes_only_the_assistants_it_touched() {
        let s: crate::model::State = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "ai_clients": [{"id": "a", "name": "A", "kind": "claude_code"}, {"id": "b", "name": "B", "kind": "cursor"}, {"id": "c", "name": "C", "kind": "cursor"}]
        }))
        .unwrap();
        let cfg = |access| AiConfig { access, tab: AiTab::None, root: false };
        // "b" was answered in its bar while the editor was open.
        let stored = BTreeMap::from([("a".to_string(), cfg(AiAccess::Free)), ("b".to_string(), cfg(AiAccess::Approve))]);
        let m = super::hosts::merged_ai(&s, &stored, BTreeMap::from([("a".to_string(), AiConfig::default()), ("c".to_string(), cfg(AiAccess::Forbidden))]));
        assert_eq!(m, BTreeMap::from([("b".to_string(), cfg(AiAccess::Approve)), ("c".to_string(), cfg(AiAccess::Forbidden))]), "back to the default removes it");
    }

    #[test]
    fn a_settings_patch_changes_only_its_keys() {
        let cur = Settings { auto_lock_minutes: 30, check_updates: false, ..Default::default() };
        let patch = |v: serde_json::Value| v.as_object().unwrap().clone();
        let n = super::view::patched_settings(&cur, patch(serde_json::json!({"disconnect_on_lock": true}))).unwrap();
        assert_eq!(n, Settings { disconnect_on_lock: true, ..cur.clone() }, "the others kept");
        assert!(super::view::patched_settings(&cur, patch(serde_json::json!({"nope": 1}))).is_err(), "unknown key");
        assert!(super::view::patched_settings(&cur, patch(serde_json::json!({"auto_lock_minutes": "x"}))).is_err(), "wrong type");
        assert!(super::view::patched_settings(&cur, patch(serde_json::json!({"auto_lock_minutes": 0}))).is_err(), "validated");
    }

    #[test]
    fn apply_to_list_changes_only_its_hosts_and_connections() {
        let mut s: crate::model::State = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "inventories": [
                {"id": "L", "context_id": "c", "name": "Web", "created_at": 0, "updated_at": 0},
                {"id": "M", "context_id": "c", "name": "Db", "created_at": 0, "updated_at": 0}
            ],
            "hosts": [
                {"id": "h1", "context_id": "c", "address": "10.0.0.1", "port": 22, "inventory_ids": ["L"],
                 "ai": {"a1": {"access": "free", "tab": "read", "root": true}}},
                {"id": "h2", "context_id": "c", "address": "10.0.0.2", "port": 22, "inventory_ids": ["M"]}
            ],
            "profiles": [
                {"id": "p1", "name": "p", "address": "10.0.0.3", "port": 22, "auth": {"type": "ask_password"}, "list_id": "L"},
                {"id": "p2", "name": "q", "address": "10.0.0.4", "port": 22, "auth": {"type": "ask_password"}}
            ],
            "ai_clients": [{"id": "a1", "name": "A", "kind": "claude_code"}, {"id": "a2", "name": "B", "kind": "cursor"}]
        }))
        .unwrap();
        let apply: ListApply = serde_json::from_value(serde_json::json!({
            "root": true, "method": "sudo_s", "login_key": null,
            "ai": {"a1": "forbidden", "a2": "approve"}
        }))
        .unwrap();
        assert_eq!(apply.login_key, Some(None), "null = automatic, not \"keep\"");
        let subjects = apply_to_list(&mut s, "L", &apply).unwrap();
        // Each subject with the assistants whose settings changed there (now forbidden or not).
        assert_eq!(
            subjects,
            vec![
                ("h1".to_string(), vec![("a1".to_string(), true), ("a2".to_string(), false)]),
                ("p:p1".to_string(), vec![("a1".to_string(), true), ("a2".to_string(), false)]),
            ]
        );
        let h1 = s.hosts.iter().find(|h| h.id == "h1").unwrap();
        assert!(h1.sudo.enabled && h1.sudo.method == SudoMethod::SudoS);
        // Forbidden drops "opens as root"; the other fields of the assistant stay.
        assert_eq!(h1.ai["a1"], AiConfig { access: AiAccess::Forbidden, tab: AiTab::Read, root: false });
        assert_eq!(h1.ai["a2"].access, AiAccess::Approve);
        let p1 = s.profiles.iter().find(|p| p.id == "p1").unwrap();
        assert!(p1.sudo.enabled && p1.ai["a2"].access == AiAccess::Approve);
        // Not in the list: unchanged.
        let h2 = s.hosts.iter().find(|h| h.id == "h2").unwrap();
        assert!(!h2.sudo.enabled && h2.ai.is_empty());
        assert!(!s.profiles.iter().find(|p| p.id == "p2").unwrap().sudo.enabled);
        // Nothing chosen = nothing changed; "Ask me" back to the default removes the entry.
        let keep: ListApply = serde_json::from_value(serde_json::json!({"ai": {"a2": "ask"}})).unwrap();
        assert_eq!(keep.login_key, None);
        apply_to_list(&mut s, "L", &keep).unwrap();
        let p1 = s.profiles.iter().find(|p| p.id == "p1").unwrap();
        assert!(p1.sudo.enabled && !p1.ai.contains_key("a2"));
        // Unknown list or assistant: refused.
        assert!(apply_to_list(&mut s, "X", &keep).is_err());
        let bad: ListApply = serde_json::from_value(serde_json::json!({"ai": {"zz": "ask"}})).unwrap();
        assert!(apply_to_list(&mut s, "L", &bad).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn import_by_path_then_sync_adds_new_and_flags_missing() {
        let d = tempfile::tempdir().unwrap();
        let app = AppState::new(d.path().join("data"));
        app.create("source sync test master pw".into()).await.unwrap();
        let file = d.path().join("hosts.ini");
        std::fs::write(&file, "web1 10.20.0.1\nweb2 10.20.0.2\n").unwrap();
        let meta = ImportMeta {
            file_name: String::new(),
            inventory_id: None,
            context_id: None,
            new_context_name: None,
            inventory_name: None,
            replace: false,
        };
        let path = file.to_string_lossy().to_string();
        let limit = 1024 * 1024;
        let r = crate::sources::read_file(&path, limit).unwrap();
        let ex = crate::sources::extract_bytes("hosts.ini", &r.bytes).unwrap();
        let rep = apply_import(&app, meta, "hosts.ini".into(), ex, Some((path.clone(), r.mtime, r.size))).await.unwrap();
        assert_eq!(rep.added, 2);
        let (inv, src) = app.read(|s| (s.inventories[0].id.clone(), s.inventories[0].source_files[0].id.clone())).await.unwrap();
        // File changes: 10.20.0.2 removed, 10.20.0.3 added.
        std::fs::write(&file, "web1 10.20.0.1\nweb3 10.20.0.3\n").unwrap();
        let sync = crate::sources::sync_source(&app, &inv, &src).await.unwrap();
        assert_eq!((sync.added, sync.missing, sync.ip_count), (1, 1, 2));
        let missing: Vec<String> = app.read(|s| s.hosts.iter().filter(|h| h.missing).map(|h| h.address.clone()).collect()).await.unwrap();
        assert_eq!(missing, vec!["10.20.0.2".to_string()], "removed host is flagged, not deleted");
        // File deleted: error recorded, hosts untouched.
        std::fs::remove_file(&file).unwrap();
        let sync = crate::sources::sync_source(&app, &inv, &src).await.unwrap();
        assert_eq!(sync.error.as_deref(), Some("file not found"));
        assert_eq!(app.read(|s| s.hosts.len()).await.unwrap(), 3);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("%7B%22a%22%3A1%7D").unwrap(), "{\"a\":1}");
        assert_eq!(percent_decode("caf%C3%A9").unwrap(), "café");
        assert!(percent_decode("%zz").is_none());
    }

    #[test]
    fn detach_hosts_removes_orphans_only() {
        let mut s = crate::model::State::new_default();
        let mk = |id: &str, invs: &[&str]| Host {
            id: id.into(),
            context_id: "c".into(),
            address: format!("10.0.0.{}", id.len()),
            port: 22,
            hostname: None,
            label: None,
            username: None,
            inventory_ids: invs.iter().map(|x| x.to_string()).collect(),
            associations: vec![],
            preferred_reference: None,
            sudo: SudoConfig::default(),
            login_key: None,
            entry_title: None,
            missing: false,
            ai: Default::default(),
        };
        s.hosts.push(mk("a", &["i1"]));
        s.hosts.push(mk("bb", &["i1", "i2"]));
        detach_hosts(&mut s, "i1", None);
        assert_eq!(s.hosts.len(), 1);
        assert_eq!(s.hosts[0].inventory_ids, vec!["i2".to_string()]);
    }

    #[test]
    fn tokens_of_deleted_live_sources_are_pruned() {
        let mut s = crate::model::State::new_default();
        let spec = LiveSourceSpec {
            id: None,
            inventory_id: None,
            context_id: None,
            new_context_name: None,
            list_name: None,
            kind: LiveSourceKind::Zabbix,
            name: "Zabbix".into(),
            url: "https://zbx.example.test".into(),
            token_id: None,
            filter: vec![],
            ca_cert_path: None,
            cert_sha256: None,
            sync_minutes: 30,
        };
        let live = live_from_spec(&spec, None);
        let id = live.id.clone();
        s.inventories.push(Inventory {
            id: "i".into(),
            context_id: "c".into(),
            name: "inv".into(),
            sources: vec![],
            created_at: 0,
            updated_at: 0,
            source_files: vec![],
            kept: vec![],
            live_sources: vec![live],
        });
        s.source_secrets.insert(id.clone(), Sensitive::new("t".into()));
        s.source_secrets.insert("left-behind".into(), Sensitive::new("old".into()));
        prune_source_secrets(&mut s);
        assert_eq!(s.source_secrets.keys().collect::<Vec<_>>(), vec![&id], "only the token of a source that still exists");
        s.inventories.clear();
        prune_source_secrets(&mut s);
        assert!(s.source_secrets.is_empty());
    }
}
