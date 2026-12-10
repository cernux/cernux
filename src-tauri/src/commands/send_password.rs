//! Password on request (Ctrl+Shift+P).

#[allow(unused_imports)]
use super::*;

#[derive(Serialize)]
pub struct PasswordCandidate {
    pub(super) provider_id: String,
    pub(super) credential_ref: String,
    pub(super) title: String,
    pub(super) username: Option<String>,
    pub(super) used_for_login: bool,
}

/// Entries that can be sent to a password prompt of this session: the login entry first, then
/// entries found for the host in the allowed managers that already know it.
#[derive(Serialize)]
pub struct PasswordCandidates {
    /// The password prompt currently shown (None: no prompt detected, sending will be refused).
    pub(super) prompt: Option<String>,
    pub(super) candidates: Vec<PasswordCandidate>,
}

#[tauri::command]
pub async fn session_password_candidates(w: WebviewWindow, st: S<'_>, session_id: String) -> AppResult<PasswordCandidates> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    let s = st.sessions.get(&session_id)?;
    let meta = s.meta.clone();
    let query = crate::providers::HostQuery { address: meta.address.clone(), port: meta.port };
    let mut out: Vec<PasswordCandidate> = Vec::new();
    let mut providers: Vec<String> = Vec::new();
    // Managers already used for this host first, then the other managers allowed for it.
    for pid in meta.refs.iter().map(|r| &r.provider_id).chain(meta.allowed.iter()) {
        if meta.allowed.contains(pid) && !providers.contains(pid) {
            providers.push(pid.clone());
        }
    }
    for pid in providers {
        let Ok(p) = st.provider(&pid).await else { continue };
        let res = tokio::time::timeout(std::time::Duration::from_secs(60), p.search(&query)).await;
        if let Ok(o) = res {
            for c in o.candidates {
                let r = CredentialRef { provider_id: pid.clone(), credential_ref: c.credential_ref.clone() };
                out.push(PasswordCandidate {
                    used_for_login: meta.refs.first() == Some(&r),
                    provider_id: pid.clone(),
                    credential_ref: c.credential_ref,
                    title: c.title,
                    username: c.username,
                });
            }
        }
    }
    // The login entry is offered even if the search could not list it.
    if let Some(first) = meta.refs.first() {
        if meta.allowed.contains(&first.provider_id) && !out.iter().any(|c| c.provider_id == first.provider_id && c.credential_ref == first.credential_ref) {
            out.insert(
                0,
                PasswordCandidate {
                    provider_id: first.provider_id.clone(),
                    credential_ref: first.credential_ref.clone(),
                    title: "Entry used to log in".into(),
                    username: None,
                    used_for_login: true,
                },
            );
        }
    }
    out.sort_by_key(|c| !c.used_for_login);
    Ok(PasswordCandidates { prompt: crate::ssh::password_prompt_line(&s.tail(512)), candidates: out })
}

/// Send one entry's password to the password prompt shown in the terminal. Explicit user
/// action only; refused unless the last line looks like a password prompt (so a mis-pressed
/// shortcut never types the password into the shell).
#[tauri::command]
pub async fn session_send_password(
    w: WebviewWindow,
    st: S<'_>,
    session_id: String,
    provider_id: String,
    credential_ref: String,
) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    send_password_to_prompt(&st, &session_id, &provider_id, &credential_ref).await
}

pub(crate) async fn send_password_to_prompt(st: &AppState, session_id: &str, provider_id: &str, credential_ref: &str) -> AppResult<()> {
    let epoch = st.epoch();
    let s = st.sessions.get(session_id)?;
    if !s.meta.allowed.iter().any(|p| p == provider_id) {
        return Err(AppError::invalid("This password manager is not allowed for this host."));
    }
    if !crate::ssh::looks_like_password_prompt(&s.tail(512)) {
        return Err(AppError::invalid("No password prompt detected in the terminal: nothing was sent."));
    }
    // Answering "Become root"'s one-time sudo prompt: the entry may be remembered for this
    // host once the root shell opens (D42).
    let sudo_prompt = s.sudo_prompt_shown();
    let query = crate::providers::HostQuery { address: s.meta.address.clone(), port: s.meta.port };
    let p = st.provider(provider_id).await?;
    let r = p.resolve(credential_ref, &query).await.map_err(|e| AppError::Other(e.to_string()))?;
    // The manager may take long (KeePassXC confirmation): never type after a lock.
    if !st.is_unlocked() || st.epoch() != epoch {
        return Err(AppError::Locked);
    }
    // Re-check right before sending (the prompt may have gone while the manager answered).
    if !crate::ssh::looks_like_password_prompt(&s.tail(512)) {
        return Err(AppError::invalid("The password prompt is no longer shown: nothing was sent."));
    }
    let sudo_prompt = sudo_prompt && s.sudo_prompt_shown();
    let mut line = zeroize::Zeroizing::new(Vec::with_capacity(r.password.len() + 1));
    line.extend_from_slice(r.password.as_bytes());
    line.push(b'\r');
    s.send(&line).await?;
    if sudo_prompt {
        let title: String = r.title.unwrap_or_else(|| "entry".into()).chars().filter(|c| !c.is_control()).take(120).collect();
        s.set_sudo_typed(Some(crate::ssh::TypedEntry { provider_id: provider_id.to_string(), credential_ref: credential_ref.to_string(), title }));
        s.set_sudo_ui(None);
    }
    Ok(())
}

/// Answer the "Become root" bar: remember the entry that opened the root shell for this host or
/// manual connection (`remember`), or just close the bar (D42).
#[tauri::command]
pub async fn session_sudo_answer(w: WebviewWindow, st: S<'_>, session_id: String, remember: bool) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    sudo_answer(&st, &session_id, remember).await
}

pub(crate) async fn sudo_answer(st: &AppState, session_id: &str, remember: bool) -> AppResult<()> {
    let s = st.sessions.get(session_id)?;
    if remember {
        let Some(crate::ssh::SudoUi::Remember { provider_id, credential_ref, title, .. }) = s.sudo_ui() else {
            return Err(AppError::invalid("There is no entry to remember."));
        };
        if !s.meta.allowed.contains(&provider_id) {
            return Err(AppError::invalid("This password manager is not allowed for this host."));
        }
        let subject = s.meta.subject.clone();
        st.mutate(move |state| {
            let c = state.sudo_config_mut(&subject)?;
            c.source = SudoSource::ProviderRef { provider_id, credential_ref, title: Some(title) };
            Ok(())
        })
        .await?;
    }
    s.set_sudo_ui(None);
    Ok(())
}
