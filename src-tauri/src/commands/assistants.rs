//! AI assistants (D43).

#[allow(unused_imports)]
use super::*;

/// The assistants' state of the tabs: every tab for the main window, its own session for a
/// detached terminal window. Never anything an assistant sent (commands are only in the bars).
#[tauri::command]
pub async fn ai_status(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<crate::ai::TabStatus>> {
    st.require_unlocked()?;
    let all = st.ai.status(&st);
    if w.label() == MAIN {
        return Ok(all);
    }
    let own = st.detached.lock().unwrap_or_else(|e| e.into_inner()).get(w.label()).cloned();
    Ok(all.into_iter().filter(|t| own.as_deref() == Some(t.session_id.as_str())).collect())
}

/// The user's answer to an assistant's consent bar in a tab (allowed choices, and "never", are
/// saved in the host's settings for that assistant).
#[tauri::command]
pub async fn ai_consent(w: WebviewWindow, st: S<'_>, session_id: String, id: u64, answer: crate::ai::ConsentAnswer) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.touch();
    let subject = st.sessions.get(&session_id)?.meta.subject.clone();
    if let Some((ai, cfg)) = st.ai.answer_consent(&session_id, id, answer)? {
        if !subject.is_empty() {
            // The host, manual connection or assistant may have been removed meanwhile.
            let _ = st
                .mutate(move |s| {
                    if s.ai_clients.iter().any(|c| c.id == ai) {
                        // "Open its terminal as root" is only set in the host's settings.
                        let root = cfg.access != AiAccess::Forbidden && s.ai_config(&subject, &ai).is_ok_and(|c| c.root);
                        s.set_ai_config(&subject, &ai, AiConfig { root, ..cfg })?;
                    }
                    Ok(())
                })
                .await;
        }
    }
    Ok(())
}

/// The main window's flow for a connection an AI assistant asked for ended (connected or not).
#[tauri::command]
pub fn ai_open_done(w: WebviewWindow, st: S<'_>, id: u64) -> AppResult<()> {
    if w.label() != MAIN {
        return Err(AppError::Forbidden);
    }
    st.ai.open_done(id);
    Ok(())
}

/// The user's answer to an approval bar.
#[tauri::command]
pub async fn ai_approve(w: WebviewWindow, st: S<'_>, session_id: String, id: u64, run: bool) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.touch();
    st.ai.answer_approval(&session_id, id, run)
}

/// Tab button "Stop": refuse what is asked, Ctrl+C to what runs.
#[tauri::command]
pub async fn ai_stop(w: WebviewWindow, st: S<'_>, session_id: String) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.ai.stop(&st, &session_id).await;
    Ok(())
}

/// Tab button "Revoke": the session is asked again next time.
#[tauri::command]
pub async fn ai_revoke(w: WebviewWindow, st: S<'_>, session_id: String) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.ai.revoke(&st, &session_id);
    Ok(())
}

#[derive(Serialize)]
pub struct AiListening {
    pub(super) listening: bool,
    pub(super) error: Option<String>,
}

/// Settings › AI assistants: whether Cernux listens.
#[tauri::command]
pub async fn ai_listening(w: WebviewWindow, st: S<'_>) -> AppResult<AiListening> {
    data_window(&w)?;
    st.require_unlocked()?;
    let (listening, error) = st.ai.listening();
    Ok(AiListening { listening, error })
}

/// A registered assistant's name: shown in bars and tab titles, so short and plain.
pub(super) fn clean_ai_name(s: &crate::model::State, name: &str, except: Option<&str>) -> AppResult<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 40 {
        return Err(AppError::invalid("Give the assistant a name of at most 40 characters."));
    }
    if n.chars().any(|c| c.is_control() || crate::ai::screen::is_invisible(c)) {
        return Err(AppError::invalid("The name contains invisible or control characters."));
    }
    if s.ai_clients.iter().any(|c| Some(c.id.as_str()) != except && c.name.to_lowercase() == n.to_lowercase()) {
        return Err(AppError::invalid("Another assistant already has this name."));
    }
    Ok(n.to_string())
}

pub(super) fn new_ai_key() -> Sensitive {
    Sensitive::new(hex::encode(crate::vault::rand_bytes::<32>()))
}

/// Register an assistant (it gets a new key). Returns its id.
#[tauri::command]
pub async fn ai_client_add(w: WebviewWindow, st: S<'_>, kind: AiKind, name: String) -> AppResult<String> {
    data_window(&w)?;
    st.require_unlocked()?;
    let id = st.mutate(move |s| {
        if s.ai_clients.len() >= 32 {
            return Err(AppError::invalid("Too many assistants."));
        }
        let name = clean_ai_name(s, &name, None)?;
        let id = new_id();
        s.ai_clients.push(AiClient { id: id.clone(), name, kind, enabled: true });
        s.ai_secrets.insert(id.clone(), new_ai_key());
        Ok(id)
    })
    .await?;
    listen_if_wanted(&st).await;
    Ok(id)
}

/// Listening follows the assistants: on while one is registered and On (D43).
async fn listen_if_wanted(st: &AppState) {
    if let Ok(on) = st.read(|s| s.ai_wanted()).await {
        st.ai.apply_settings(on);
    }
}

/// Rename, turn on or off. Turning it off ends its connections now.
#[tauri::command]
pub async fn ai_client_update(w: WebviewWindow, st: S<'_>, id: String, name: Option<String>, enabled: Option<bool>) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    let id2 = id.clone();
    let renamed = st
        .mutate(move |s| {
            let name = match name {
                Some(n) => Some(clean_ai_name(s, &n, Some(&id2))?),
                None => None,
            };
            let c = s.ai_clients.iter_mut().find(|c| c.id == id2).ok_or_else(|| AppError::NotFound("assistant".into()))?;
            if let Some(n) = &name {
                c.name = n.clone();
            }
            if let Some(e) = enabled {
                c.enabled = e;
            }
            Ok(name)
        })
        .await?;
    if let Some(n) = renamed {
        st.ai.rename_ai(&id, &n);
    }
    if enabled == Some(false) {
        st.ai.disconnect_ai(&id);
    }
    listen_if_wanted(&st).await;
    Ok(())
}

/// A new key: the old one stops working (its connections end now); the assistant must be set
/// up again.
#[tauri::command]
pub async fn ai_client_new_key(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    let id2 = id.clone();
    st.mutate(move |s| {
        if !s.ai_clients.iter().any(|c| c.id == id2) {
            return Err(AppError::NotFound("assistant".into()));
        }
        s.ai_secrets.insert(id2, new_ai_key());
        Ok(())
    })
    .await?;
    st.ai.disconnect_ai(&id);
    Ok(())
}

/// Remove an assistant: its key, its settings on every host, its connections.
#[tauri::command]
pub async fn ai_client_remove(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    let id2 = id.clone();
    st.mutate(move |s| {
        s.ai_clients.retain(|c| c.id != id2);
        s.prune_ai_configs();
        Ok(())
    })
    .await?;
    st.ai.disconnect_ai(&id);
    listen_if_wanted(&st).await;
    Ok(())
}

#[derive(Serialize)]
pub struct AiSetupView {
    /// None: no key (restored from a backup without credentials): make a new one first.
    pub(super) setup: Option<crate::ai::bundle::Setup>,
    /// The path of this program could not be found.
    pub(super) no_program: bool,
}

/// How to set the assistant up (contains its key: shown on request, in Settings only).
#[tauri::command]
pub async fn ai_client_setup(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<AiSetupView> {
    data_window(&w)?;
    st.require_unlocked()?;
    let (c, key) = st
        .read(move |s| {
            let c = s.ai_clients.iter().find(|c| c.id == id).cloned().ok_or_else(|| AppError::NotFound("assistant".into()))?;
            let key = s.ai_secrets.get(&c.id).map(|k| Sensitive::new(k.expose().to_string()));
            Ok::<_, AppError>((c, key))
        })
        .await??;
    let Some(key) = key.filter(|k| !k.is_empty()) else { return Ok(AiSetupView { setup: None, no_program: false }) };
    let setup = crate::ai::bundle::setup(&c, key.expose());
    Ok(AiSetupView { no_program: setup.is_none(), setup })
}

/// Save the Claude Desktop bundle (.mcpb, with the assistant's key) where the user chose.
#[tauri::command]
pub async fn ai_bundle_save(w: WebviewWindow, st: S<'_>, id: String, path: String) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    let p = std::path::PathBuf::from(clean_path(&path).ok_or_else(|| AppError::invalid("Choose where to save the file."))?);
    if !p.is_absolute() || p.extension().and_then(|e| e.to_str()) != Some("mcpb") {
        return Err(AppError::invalid("The file name must end with .mcpb."));
    }
    let key = st
        .read(move |s| s.ai_secrets.get(&id).filter(|k| !k.is_empty()).map(|k| Sensitive::new(k.expose().to_string())))
        .await?
        .ok_or_else(|| AppError::invalid("This assistant has no key: make a new one first."))?;
    tokio::task::spawn_blocking(move || crate::ai::bundle::write_bundle(&p, key.expose()))
        .await
        .map_err(|_| AppError::Other("internal error".into()))?
        .map_err(|e| AppError::Other(format!("Could not write the extension: {e}")))
}
