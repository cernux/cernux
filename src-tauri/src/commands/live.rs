//! Live sources (Zabbix, Proxmox VE).

#[allow(unused_imports)]
use super::*;

/// A live source as edited in Settings. `id` = None: a new source, added to `inventory_id` or to
/// a new list (in `context_id`, or a new context).
#[derive(Deserialize)]
pub struct LiveSourceSpec {
    pub(super) id: Option<String>,
    pub(super) inventory_id: Option<String>,
    pub(super) context_id: Option<String>,
    pub(super) new_context_name: Option<String>,
    pub(super) list_name: Option<String>,
    pub(super) kind: LiveSourceKind,
    pub(super) name: String,
    pub(super) url: String,
    #[serde(default)]
    pub(super) token_id: Option<String>,
    #[serde(default)]
    pub(super) filter: Vec<String>,
    #[serde(default)]
    pub(super) ca_cert_path: Option<String>,
    #[serde(default)]
    pub(super) cert_sha256: Option<String>,
    pub(super) sync_minutes: u32,
}

#[derive(Serialize)]
pub struct LiveTestResult {
    pub(super) ok: bool,
    pub(super) count: usize,
    pub(super) skipped: usize,
    /// A few "name (address)" to recognise the right server.
    pub(super) sample: Vec<String>,
    pub(super) error: Option<String>,
    /// Untrusted certificate: its fingerprint, to compare with the server and confirm.
    pub(super) fingerprint: Option<String>,
    pub(super) cert_changed: bool,
}

/// The source described by `spec`, keeping the sync results of `existing`.
pub(super) fn live_from_spec(spec: &LiveSourceSpec, existing: Option<&LiveSource>) -> LiveSource {
    let opt = |o: &Option<String>| o.as_deref().map(str::trim).filter(|x| !x.is_empty()).map(str::to_string);
    let mut l = existing.cloned().unwrap_or_else(|| LiveSource {
        id: new_id(),
        kind: spec.kind,
        name: String::new(),
        url: String::new(),
        token_id: None,
        filter: vec![],
        ca_cert_path: None,
        cert_sha256: None,
        sync_minutes: crate::model::default_sync_minutes(),
        addresses: vec![],
        names: Default::default(),
        last_sync: 0,
        error: None,
        ip_count: 0,
        skipped: 0,
        has_token: false,
        known: Default::default(),
    });
    if l.kind != spec.kind || crate::live::proxmox::base(&l.url) != crate::live::proxmox::base(&spec.url) {
        // Another server: its guests have the same numbers as other machines.
        l.known.clear();
    }
    l.kind = spec.kind;
    l.name = spec.name.trim().to_string();
    l.url = spec.url.trim().to_string();
    l.token_id = opt(&spec.token_id).filter(|_| spec.kind == LiveSourceKind::Proxmox);
    l.filter = spec.filter.iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect();
    l.ca_cert_path = spec.ca_cert_path.as_deref().and_then(clean_path);
    l.cert_sha256 = spec.cert_sha256.as_deref().and_then(crate::net::parse_fingerprint).map(hex::encode);
    l.sync_minutes = spec.sync_minutes;
    l.has_token = false;
    l
}

pub(super) fn find_live<'a>(s: &'a crate::model::State, id: &str) -> Option<(&'a Inventory, &'a LiveSource)> {
    s.inventories.iter().find_map(|i| i.live_sources.iter().find(|l| l.id == id).map(|l| (i, l)))
}

/// The saved token is only sent to the server, token id and trust settings it was entered for.
pub(super) const LIVE_TOKEN_SCOPE_CHANGED: &str =
    "The address, token ID or certificate changed: enter the API token again.";

/// Try a source without saving it: how many hosts it would list, or why it cannot.
#[tauri::command]
pub async fn live_source_test(w: WebviewWindow, st: S<'_>, spec: LiveSourceSpec, token: Option<Sensitive>) -> AppResult<LiveTestResult> {
    data_window(&w)?;
    st.require_unlocked()?;
    let epoch = st.epoch();
    let (src, stored, held_back) = st
        .read(|s| {
            let existing = spec.id.as_deref().and_then(|id| find_live(s, id)).map(|(_, l)| l);
            let src = live_from_spec(&spec, existing);
            // The stored token only goes to the server it was entered for.
            let has = existing.is_some_and(|e| s.source_secrets.contains_key(&e.id));
            let same = existing.is_some_and(|e| e.same_secret_scope(&src));
            let stored = existing.filter(|_| same).and_then(|e| s.source_secrets.get(&e.id).cloned());
            (src, stored, has && !same)
        })
        .await?;
    let typed = token.filter(|t| !t.is_empty());
    let fail = |error: String, fingerprint: Option<String>, cert_changed: bool| LiveTestResult { ok: false, count: 0, skipped: 0, sample: vec![], error: Some(error), fingerprint, cert_changed };
    if typed.is_none() && held_back {
        return Ok(fail(LIVE_TOKEN_SCOPE_CHANGED.into(), None, false));
    }
    let token = typed.or(stored).unwrap_or_default();
    if let Err(e) = crate::live::validate(&src) {
        return Ok(fail(e, None, false));
    }
    let Some(res) = crate::sources::unless_locked(&st, epoch, crate::live::fetch(&src, token.expose())).await else {
        return Err(AppError::Locked);
    };
    Ok(match res {
        Ok(f) => LiveTestResult {
            ok: true,
            count: f.hosts.len(),
            skipped: f.skipped,
            sample: f.hosts.iter().take(5).map(|(a, n)| if n.is_empty() { a.clone() } else { format!("{n} ({a})") }).collect(),
            error: None,
            fingerprint: None,
            cert_changed: false,
        },
        Err(crate::live::LiveError::Net(e @ crate::net::NetError::Untrusted { .. })) => {
            let crate::net::NetError::Untrusted { fingerprint, changed, .. } = &e else { unreachable!() };
            fail(e.to_string(), fingerprint.clone(), *changed)
        }
        Err(e) => fail(e.to_string(), None, false),
    })
}

/// Save a live source (new or edited); returns (list id, source id). The UI syncs it next.
#[tauri::command]
pub async fn live_source_save(w: WebviewWindow, st: S<'_>, spec: LiveSourceSpec, token: Option<Sensitive>) -> AppResult<(String, String)> {
    data_window(&w)?;
    let list_name = opt_name(spec.list_name.clone(), "list name")?;
    let new_ctx = opt_name(spec.new_context_name.clone(), "context name")?;
    let token = token.map(|t| Sensitive::new(t.expose().trim().to_string())).filter(|t| !t.is_empty());
    // API tokens (Zabbix, Proxmox VE) are printable ASCII without spaces: anything else is a
    // copy-paste accident that would only fail later, less clearly.
    if token.as_ref().is_some_and(|t| t.expose().len() > 1024 || !t.expose().chars().all(|c| c.is_ascii_graphic())) {
        return Err(AppError::invalid("The API token contains spaces or invalid characters: copy it again."));
    }
    st.mutate(move |s| {
        if let Some(id) = &spec.id {
            let (inv_id, old) = find_live(s, id).map(|(i, l)| (i.id.clone(), l.clone())).ok_or_else(|| AppError::NotFound("source".into()))?;
            // (The form clears the trusted certificate when the address changes: one that comes
            // with a new address was confirmed for it.)
            let new = live_from_spec(&spec, Some(&old));
            crate::live::validate(&new).map_err(AppError::invalid)?;
            // Another server, token id or trust: the stored token must not follow it.
            if !old.same_secret_scope(&new) {
                s.source_secrets.remove(id);
            }
            if let Some(t) = token {
                s.source_secrets.insert(id.clone(), t);
            }
            let inv = s.inventories.iter_mut().find(|i| i.id == inv_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
            if let Some(slot) = inv.live_sources.iter_mut().find(|l| &l.id == id) {
                *slot = new;
            }
            return Ok((inv_id, id.clone()));
        }
        let src = live_from_spec(&spec, None);
        crate::live::validate(&src).map_err(AppError::invalid)?;
        let inventory_id = match &spec.inventory_id {
            Some(inv_id) => {
                s.inventories.iter().find(|i| &i.id == inv_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
                inv_id.clone()
            }
            None => {
                let context_id = match &spec.context_id {
                    Some(cid) => s.context(cid).ok_or_else(|| AppError::NotFound("context".into()))?.id.clone(),
                    None => {
                        let name = new_ctx.unwrap_or_else(|| "Default".into());
                        match s.contexts.iter().find(|c| c.name == name) {
                            Some(c) => c.id.clone(),
                            None => {
                                let id = new_id();
                                s.contexts.push(Context { id: id.clone(), name, allowed_providers: None });
                                id
                            }
                        }
                    }
                };
                let now = now_secs();
                let id = new_id();
                s.inventories.push(Inventory {
                    id: id.clone(),
                    context_id,
                    name: list_name.unwrap_or_else(|| src.name.clone()),
                    sources: vec![],
                    created_at: now,
                    updated_at: now,
                    source_files: vec![],
                    kept: vec![],
                    live_sources: vec![],
                });
                id
            }
        };
        let src_id = src.id.clone();
        if let Some(t) = token {
            s.source_secrets.insert(src_id.clone(), t);
        }
        if let Some(inv) = s.inventories.iter_mut().find(|i| i.id == inventory_id) {
            inv.live_sources.push(src);
        }
        Ok((inventory_id, src_id))
    })
    .await
}

#[tauri::command]
pub async fn live_source_sync(w: WebviewWindow, st: S<'_>, inventory_id: String, source_id: String) -> AppResult<crate::sources::SyncReport> {
    data_window(&w)?;
    st.require_unlocked()?;
    crate::sources::sync_live(&st, &inventory_id, &source_id).await
}

/// API tokens of live sources that no longer exist (the list was deleted, or by versions that
/// left them behind) are removed from the vault.
pub(super) fn prune_source_secrets(s: &mut crate::model::State) {
    let ids: std::collections::HashSet<String> = s.inventories.iter().flat_map(|i| i.live_sources.iter().map(|l| l.id.clone())).collect();
    s.source_secrets.retain(|id, _| ids.contains(id));
}

/// Stop syncing a server. Its hosts stay in the list (now "kept"); the token is deleted.
#[tauri::command]
pub async fn live_source_remove(w: WebviewWindow, st: S<'_>, inventory_id: String, source_id: String) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        let inv = s.inventories.iter_mut().find(|i| i.id == inventory_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
        if let Some(pos) = inv.live_sources.iter().position(|l| l.id == source_id) {
            let l = inv.live_sources.remove(pos);
            let mut kept: std::collections::HashSet<String> = inv.kept.iter().cloned().collect();
            for a in l.addresses {
                if kept.insert(a.clone()) {
                    inv.kept.push(a);
                }
            }
        }
        s.source_secrets.remove(&source_id);
        prune_source_secrets(s);
        crate::sources::recompute_missing(s, &inventory_id);
        Ok(())
    })
    .await
}

/// Review of hosts no longer in their source files: keep them (no longer flagged).
#[tauri::command]
pub async fn hosts_keep(w: WebviewWindow, st: S<'_>, host_ids: Vec<String>) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        let targets: Vec<(String, Vec<String>)> =
            s.hosts.iter().filter(|h| host_ids.contains(&h.id)).map(|h| (h.address.clone(), h.inventory_ids.clone())).collect();
        for (addr, invs) in targets {
            for inv in s.inventories.iter_mut().filter(|i| invs.contains(&i.id)) {
                if !inv.kept.contains(&addr) {
                    inv.kept.push(addr.clone());
                }
            }
        }
        for h in s.hosts.iter_mut().filter(|h| host_ids.contains(&h.id)) {
            h.missing = false;
        }
        Ok(())
    })
    .await
}

pub(super) fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[tauri::command]
pub async fn inventory_rename(w: WebviewWindow, st: S<'_>, id: String, name: String) -> AppResult<()> {
    data_window(&w)?;
    let name = clean_name(&name, "inventory name")?;
    st.mutate(|s| {
        s.inventories.iter_mut().find(|i| i.id == id).ok_or_else(|| AppError::NotFound("inventory".into()))?.name = name;
        Ok(())
    })
    .await
}

pub(super) fn detach_hosts(s: &mut crate::model::State, inventory_id: &str, host_ids: Option<&[String]>) {
    for h in s.hosts.iter_mut() {
        if host_ids.is_none_or(|ids| ids.contains(&h.id)) {
            h.inventory_ids.retain(|i| i != inventory_id);
        }
    }
    // Hosts that belonged only to this inventory are removed with their associations.
    s.hosts.retain(|h| !h.inventory_ids.is_empty());
}

#[tauri::command]
pub async fn inventory_delete(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        detach_hosts(s, &id, None);
        s.inventories.retain(|i| i.id != id);
        // Its live sources go with it: so do their API tokens.
        prune_source_secrets(s);
        // Manual connections placed in this list go back to "Manual connections".
        for p in s.profiles.iter_mut().filter(|p| p.list_id.as_deref() == Some(id.as_str())) {
            p.list_id = None;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn inventory_remove_hosts(w: WebviewWindow, st: S<'_>, inventory_id: String, host_ids: Vec<String>) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        detach_hosts(s, &inventory_id, Some(&host_ids));
        Ok(())
    })
    .await
}
