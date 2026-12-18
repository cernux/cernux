//! Password managers (providers).

#[allow(unused_imports)]
use super::*;

#[derive(Deserialize)]
pub struct ProviderInput {
    pub(super) id: Option<String>,
    pub(super) kind: ProviderKind,
    pub(super) name: String,
    pub(super) enabled: bool,
    pub(super) endpoint: Option<String>,
    pub(super) server_url: Option<String>,
    pub(super) cli_path: Option<String>,
    #[serde(default)]
    pub(super) ca_cert_path: Option<String>,
    #[serde(default = "yes")]
    pub(super) use_system_ca: bool,
    #[serde(default)]
    pub(super) remember_master_password: bool,
    /// Bitwarden personal API key; `None`/empty keeps the stored value.
    pub(super) client_id: Option<String>,
    pub(super) client_secret: Option<String>,
    /// 1Password account and vault.
    #[serde(default)]
    pub(super) account: Option<String>,
    #[serde(default)]
    pub(super) vault: Option<String>,
    /// Passbolt private key file.
    #[serde(default)]
    pub(super) key_path: Option<String>,
}

pub(super) fn yes() -> bool {
    true
}

#[tauri::command]
pub async fn provider_save(w: WebviewWindow, st: S<'_>, input: ProviderInput) -> AppResult<String> {
    data_window(&w)?;
    let name = clean_name(&input.name, "name")?;
    let trim = |o: Option<String>| o.and_then(|x| clean_path(&x));
    let mut inst_tmp = ProviderInstance {
        id: input.id.clone().unwrap_or_default(),
        kind: input.kind,
        name,
        enabled: input.enabled,
        endpoint: trim(input.endpoint),
        server_url: trim(input.server_url),
        cli_path: trim(input.cli_path),
        ca_cert_path: trim(input.ca_cert_path),
        use_system_ca: input.use_system_ca,
        remember_master_password: input.remember_master_password && input.kind == ProviderKind::Bitwarden,
        account: input.account.as_deref().map(str::trim).filter(|s| !s.is_empty() && input.kind == ProviderKind::Onepassword).map(str::to_string),
        vault: input.vault.as_deref().map(str::trim).filter(|s| !s.is_empty() && input.kind == ProviderKind::Onepassword).map(str::to_string),
        key_path: trim(input.key_path).filter(|_| input.kind == ProviderKind::Passbolt),
    };
    inst_tmp.normalize();
    // Static validation through the connector itself.
    crate::providers::build(&inst_tmp, None, &st.runtime_dir(), &Default::default())
        .validate_config()
        .map_err(AppError::Invalid)?;
    let client_id = trim(input.client_id).map(Sensitive::new);
    let client_secret = trim(input.client_secret).map(Sensitive::new);
    let mut scope_changed = false;
    let id = st
        .mutate(|s| {
            let id = match &input.id {
                Some(id) => {
                    let p = s.providers.iter_mut().find(|p| &p.id == id).ok_or_else(|| AppError::NotFound("password manager".into()))?;
                    if p.kind != inst_tmp.kind {
                        return Err(AppError::invalid("The type of a password manager cannot be changed."));
                    }
                    // Server, bw executable, CA or socket changed: the stored credentials (API key,
                    // remembered master password, KeePassXC pairing) must not go to the new one.
                    scope_changed = !p.same_secret_scope(&inst_tmp);
                    *p = ProviderInstance { id: id.clone(), ..inst_tmp.clone() };
                    id.clone()
                }
                None => {
                    let id = new_id();
                    s.providers.push(ProviderInstance { id: id.clone(), ..inst_tmp.clone() });
                    id
                }
            };
            if scope_changed {
                s.provider_secrets.remove(&id);
            }
            if inst_tmp.kind == ProviderKind::Bitwarden {
                let (old_id, old_sec, old_master) = match s.provider_secrets.get(&id) {
                    Some(ProviderSecret::Bitwarden { client_id, client_secret, master_password }) => {
                        (Some(client_id.clone()), Some(client_secret.clone()), master_password.clone())
                    }
                    _ => (None, None, None),
                };
                // Turning "remember" off deletes the stored master password.
                let master = old_master.filter(|_| inst_tmp.remember_master_password);
                if let (Some(cid), Some(cs)) = (client_id.or(old_id), client_secret.or(old_sec)) {
                    if !cid.expose().starts_with("user.") {
                        return Err(AppError::invalid(
                            "Use a personal API key: its client_id starts with \"user.\".",
                        ));
                    }
                    s.provider_secrets
                        .insert(id.clone(), ProviderSecret::Bitwarden { client_id: cid, client_secret: cs, master_password: master });
                }
            }
            Ok(id)
        })
        .await?;
    st.rebuild_provider(&id).await?;
    Ok(id)
}

#[tauri::command]
pub async fn provider_delete(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        s.providers.retain(|p| p.id != id);
        s.provider_secrets.remove(&id);
        s.forget_provider(&id);
        Ok(())
    })
    .await?;
    st.rebuild_provider(&id).await
}

#[tauri::command]
pub async fn provider_forget_pairing(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        s.provider_secrets.remove(&id);
        Ok(())
    })
    .await?;
    st.rebuild_provider(&id).await
}

#[derive(Serialize)]
pub struct ProviderStatusView {
    pub(super) state: ProviderState,
    pub(super) message: Option<String>,
    pub(super) action: Option<ProviderAction>,
}

#[tauri::command]
pub async fn provider_status(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<ProviderStatusView> {
    data_window(&w)?;
    let p = st.provider(&id).await?;
    // Asked by the user: one that did not answer is checked now (D49).
    if let Some(u) = p.unanswered().filter(|u| u.is_marked()) {
        u.end_check(p.answers().await);
    }
    let (state, message, action) = p.status().await;
    Ok(ProviderStatusView { state, message, action })
}

/// Retry: forget that a password manager did not answer, so its next use tries it (D49).
#[tauri::command]
pub async fn provider_retry(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    if let Some(u) = st.provider(&id).await?.unanswered() {
        u.clear();
    }
    Ok(())
}

/// Pair (KeePass) or unlock (Bitwarden: master password typed by the user, never stored).
#[tauri::command]
pub async fn provider_authenticate(w: WebviewWindow, st: S<'_>, id: String, password: Option<String>) -> AppResult<ProviderStatusView> {
    data_window(&w)?;
    let p = st.provider(&id).await?;
    let epoch = st.epoch();
    let input = match password {
        Some(pw) => AuthInput::MasterPassword(Sensitive::new(pw)),
        None => AuthInput::None,
    };
    let out = p.authenticate(input).await;
    if st.epoch() != epoch {
        p.lock().await;
        return Err(AppError::Locked);
    }
    // The configuration may have changed while waiting (another server, "remember" unticked,
    // pairing forgotten, deleted): a secret from the old runtime must not be stored for it.
    if !st.is_current_provider(&id, &p, epoch).await {
        return Err(AppError::invalid("The password manager settings changed meanwhile. Try again."));
    }
    if let Some(sec) = out.updated_secret {
        st.mutate(|s| {
            s.provider_secrets.insert(id.clone(), sec);
            Ok(())
        })
        .await?;
    }
    Ok(ProviderStatusView { state: out.state, message: out.message, action: None })
}

#[tauri::command]
pub async fn provider_lock(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.provider(&id).await?;
    // A fresh runtime replaces it: the old one is closed and signed out / locked, and the user
    // can sign in or unlock again (a closed runtime refuses all work until Cernux relocks).
    st.rebuild_provider(&id).await?;
    Ok(())
}

/// Password managers found on this computer, for the first steps (KeePassXC running with its
/// browser integration, the bw / op / passbolt tools installed). Looks at files only.
#[tauri::command]
pub async fn providers_detect(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<ProviderKind>> {
    main_only(&w)?;
    st.require_unlocked()?;
    use crate::providers::cli::installed;
    let exe = |n: &str| if cfg!(windows) { format!("{n}.exe") } else { n.to_string() };
    let found = tokio::task::spawn_blocking(move || {
        let mut v = Vec::new();
        if crate::providers::keepass::running() {
            v.push(ProviderKind::Keepassxc);
        }
        // Bitwarden: the same candidates its connector runs (bw.cmd from npm on Windows, nvm,
        // Volta...), files only.
        let bw_names: &[&str] = if cfg!(windows) { &["bw.exe", "bw.cmd"] } else { &["bw"] };
        let bw_found = installed(bw_names) || crate::providers::bitwarden::executables(None).iter().any(|p| std::path::Path::new(p).is_absolute() && std::path::Path::new(p).is_file());
        if bw_found {
            v.push(ProviderKind::Bitwarden);
        }
        for (kind, name) in [(ProviderKind::Onepassword, "op"), (ProviderKind::Passbolt, "passbolt")] {
            if installed(&[&exe(name)]) {
                v.push(kind);
            }
        }
        v
    })
    .await
    .unwrap_or_default();
    Ok(found)
}

