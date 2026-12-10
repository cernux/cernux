//! Contexts and inventories (lists of addresses).

#[allow(unused_imports)]
use super::*;

#[tauri::command]
pub async fn context_create(w: WebviewWindow, st: S<'_>, name: String) -> AppResult<String> {
    data_window(&w)?;
    let name = clean_name(&name, "context name")?;
    st.mutate(|s| {
        let id = new_id();
        s.contexts.push(Context { id: id.clone(), name, allowed_providers: None });
        Ok(id)
    })
    .await
}

#[tauri::command]
pub async fn context_update(
    w: WebviewWindow,
    st: S<'_>,
    id: String,
    name: String,
    allowed_providers: Option<Vec<String>>,
) -> AppResult<()> {
    data_window(&w)?;
    let name = clean_name(&name, "context name")?;
    st.mutate(|s| {
        if let Some(list) = &allowed_providers {
            if list.iter().any(|p| s.provider(p).is_none()) {
                return Err(AppError::invalid("Unknown password manager."));
            }
        }
        let c = s.contexts.iter_mut().find(|c| c.id == id).ok_or_else(|| AppError::NotFound("context".into()))?;
        c.name = name;
        c.allowed_providers = allowed_providers;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn context_delete(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| delete_context(s, &id)).await
}

pub(super) fn delete_context(s: &mut crate::model::State, id: &str) -> AppResult<()> {
    if s.inventories.iter().any(|i| i.context_id == id) || s.hosts.iter().any(|h| h.context_id == id) {
        return Err(AppError::invalid("Delete the lists of this context first."));
    }
    // A manual connection keeps the context's password-manager limits: move or delete it first.
    if let Some(p) = s.profiles.iter().find(|p| p.context_id.as_deref() == Some(id)) {
        return Err(AppError::invalid(format!("The manual connection \"{}\" uses this context: change or delete it first.", p.name)));
    }
    s.contexts.retain(|c| c.id != id);
    Ok(())
}

#[derive(Deserialize)]
pub struct ImportMeta {
    #[serde(default)]
    pub(super) file_name: String,
    pub(super) inventory_id: Option<String>,
    pub(super) context_id: Option<String>,
    pub(super) new_context_name: Option<String>,
    pub(super) inventory_name: Option<String>,
    /// The file is the full new version of the inventory: report hosts no longer present.
    #[serde(default)]
    pub(super) replace: bool,
}

#[derive(Serialize)]
pub struct MissingHost {
    pub(super) host_id: String,
    pub(super) address: String,
}

#[derive(Serialize)]
pub struct ImportReport {
    pub(super) inventory_id: String,
    pub(super) context_id: String,
    pub(super) file_name: String,
    pub(super) added: usize,
    pub(super) already_present: usize,
    pub(super) special: Vec<Special>,
    pub(super) truncated: bool,
    pub(super) missing: Vec<MissingHost>,
}

/// Import one text file (raw bytes in the request body; metadata JSON in a header).
/// The content is parsed as untrusted data and dropped; only addresses are kept.
#[tauri::command]
pub async fn inventory_import(w: WebviewWindow, st: S<'_>, request: Request<'_>) -> AppResult<ImportReport> {
    data_window(&w)?;
    st.require_unlocked()?;
    let meta_raw = request
        .headers()
        .get("x-import-meta")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| AppError::invalid("Missing import metadata."))?;
    let meta_json = percent_decode(meta_raw).ok_or_else(|| AppError::invalid("Invalid import metadata."))?;
    let meta: ImportMeta = serde_json::from_str(&meta_json).map_err(|_| AppError::invalid("Invalid import metadata."))?;
    let file_name = clean_name(&meta.file_name, "file name")?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(AppError::invalid("Expected file content."));
    };
    let (limit, default_port) = st.read(|s| (s.settings.max_import_mib as usize * 1024 * 1024, s.settings.default_port)).await?;
    if bytes.len() > limit {
        return Err(AppError::invalid(format!("{file_name} is larger than the import limit ({} MiB).", limit / 1024 / 1024)));
    }
    // block_in_place (not spawn_blocking): parses the request body in place instead of copying up
    // to the import limit (200 MiB) first.
    let ex = tokio::task::block_in_place(|| crate::sources::extract_bytes(&file_name, bytes))
        .map_err(|e| AppError::invalid(format!("{file_name}: {e}")))?;
    let _ = default_port;
    // Pasted text / browser file: no path, so the addresses are "kept" in synced inventories.
    apply_import(&st, meta, file_name, ex, None).await
}

/// Import one file by path: the file becomes a synced source of the inventory.
#[tauri::command]
pub async fn inventory_import_path(w: WebviewWindow, st: S<'_>, path: String, meta: ImportMeta) -> AppResult<ImportReport> {
    data_window(&w)?;
    st.require_unlocked()?;
    let path = clean_path(&path).ok_or_else(|| AppError::invalid("Invalid file path."))?;
    let file_name = std::path::Path::new(&path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or_else(|| AppError::invalid("Invalid file path."))?;
    let file_name = clean_name(&file_name, "file name")?;
    let limit = st.read(|s| s.settings.max_import_mib as usize * 1024 * 1024).await?;
    let (p2, n2) = (path.clone(), file_name.clone());
    let (ex, mtime, size) = tokio::task::spawn_blocking(move || {
        let r = crate::sources::read_file(&p2, limit)?;
        crate::sources::extract_bytes(&n2, &r.bytes).map(|ex| (ex, r.mtime, r.size)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| AppError::Other("internal error".into()))?
    .map_err(|e| AppError::invalid(format!("{file_name}: {e}")))?;
    apply_import(&st, meta, file_name, ex, Some((path, mtime, size))).await
}

pub(super) async fn apply_import(
    st: &AppState,
    meta: ImportMeta,
    file_name: String,
    ex: discovery::Extraction,
    source: Option<(String, u64, u64)>,
) -> AppResult<ImportReport> {
    let inv_name = opt_name(meta.inventory_name.clone(), "inventory name")?;
    let new_ctx = opt_name(meta.new_context_name.clone(), "context name")?;
    st.mutate(move |s| {
        let now = now_secs();
        // Context
        let context_id = if let Some(inv_id) = &meta.inventory_id {
            s.inventories.iter().find(|i| &i.id == inv_id).ok_or_else(|| AppError::NotFound("inventory".into()))?.context_id.clone()
        } else if let Some(cid) = &meta.context_id {
            s.context(cid).ok_or_else(|| AppError::NotFound("context".into()))?.id.clone()
        } else {
            let name = new_ctx.unwrap_or_else(|| "Default".into());
            match s.contexts.iter().find(|c| c.name == name) {
                Some(c) => c.id.clone(),
                None => {
                    let id = new_id();
                    s.contexts.push(Context { id: id.clone(), name, allowed_providers: None });
                    id
                }
            }
        };
        // Inventory
        let inventory_id = match &meta.inventory_id {
            Some(id) => id.clone(),
            None => {
                let id = new_id();
                s.inventories.push(Inventory {
                    id: id.clone(),
                    context_id: context_id.clone(),
                    name: inv_name.unwrap_or_else(|| file_name.clone()),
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
        let (added, present) = crate::sources::add_hosts(s, &context_id, &inventory_id, &ex.hosts);
        let missing = if meta.replace {
            let listed: std::collections::HashSet<&str> = ex.hosts.iter().map(String::as_str).collect();
            s.hosts
                .iter()
                .filter(|h| h.inventory_ids.contains(&inventory_id) && !listed.contains(h.address.as_str()))
                .map(|h| MissingHost { host_id: h.id.clone(), address: h.address.clone() })
                .collect()
        } else {
            vec![]
        };
        let inv = s.inventories.iter_mut().find(|i| i.id == inventory_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
        if !inv.sources.contains(&file_name) {
            inv.sources.push(file_name.clone());
        }
        match source {
            Some((path, mtime, size)) => {
                let f = SourceFile {
                    id: new_id(),
                    path: path.clone(),
                    name: file_name.clone(),
                    ip_count: ex.hosts.len(),
                    addresses: ex.hosts.clone(),
                    last_sync: now,
                    mtime,
                    size,
                    error: None,
                };
                match inv.source_files.iter_mut().find(|x| x.path == path) {
                    Some(x) => *x = SourceFile { id: x.id.clone(), ..f },
                    None => inv.source_files.push(f),
                }
            }
            None => {
                let mut kept: std::collections::HashSet<String> = inv.kept.iter().cloned().collect();
                for a in &ex.hosts {
                    if kept.insert(a.clone()) {
                        inv.kept.push(a.clone());
                    }
                }
            }
        }
        inv.updated_at = now;
        crate::sources::recompute_missing(s, &inventory_id);
        Ok(ImportReport {
            inventory_id,
            context_id,
            file_name,
            added,
            already_present: present,
            special: ex.special,
            truncated: ex.truncated,
            missing,
        })
    })
    .await
}

#[tauri::command]
pub async fn source_sync(w: WebviewWindow, st: S<'_>, inventory_id: String, source_id: String) -> AppResult<crate::sources::SyncReport> {
    data_window(&w)?;
    st.require_unlocked()?;
    crate::sources::sync_source(&st, &inventory_id, &source_id).await
}

/// Stop syncing a file. Its hosts stay (now "kept"); delete the inventory to remove them.
#[tauri::command]
pub async fn source_remove(w: WebviewWindow, st: S<'_>, inventory_id: String, source_id: String) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        let inv = s.inventories.iter_mut().find(|i| i.id == inventory_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
        if let Some(pos) = inv.source_files.iter().position(|f| f.id == source_id) {
            let f = inv.source_files.remove(pos);
            let mut kept: std::collections::HashSet<String> = inv.kept.iter().cloned().collect();
            for a in f.addresses {
                if kept.insert(a.clone()) {
                    inv.kept.push(a);
                }
            }
        }
        crate::sources::recompute_missing(s, &inventory_id);
        Ok(())
    })
    .await
}
