//! Hosts.

#[allow(unused_imports)]
use super::*;

#[derive(Deserialize)]
pub struct HostPatch {
    pub(super) port: u16,
    pub(super) hostname: Option<String>,
    pub(super) label: Option<String>,
    pub(super) username: Option<String>,
    pub(super) sudo: SudoConfig,
    /// Absent = keep; null = forget; value = set.
    #[serde(default, deserialize_with = "double_option")]
    pub(super) login_key: Option<Option<LoginKey>>,
    /// Each AI assistant's settings for this host (D43); absent = keep.
    #[serde(default)]
    pub(super) ai: Option<BTreeMap<String, AiConfig>>,
}

/// AI settings as saved: only registered assistants, defaults left out.
pub(super) fn clean_ai_map(s: &crate::model::State, m: BTreeMap<String, AiConfig>) -> BTreeMap<String, AiConfig> {
    m.into_iter()
        .map(|(k, mut v)| {
            v.root &= v.access != AiAccess::Forbidden;
            (k, v)
        })
        .filter(|(k, v)| *v != AiConfig::default() && s.ai_clients.iter().any(|c| &c.id == k))
        .collect()
}

/// Distinguishes an absent field (None) from an explicit null (Some(None)).
pub(super) fn double_option<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::deserialize(d)?))
}

pub(super) fn clean_login_key(k: Option<LoginKey>) -> AppResult<Option<LoginKey>> {
    Ok(match k {
        Some(LoginKey::File { path, passphrase_ref }) => {
            let path = clean_path(&path).ok_or_else(|| AppError::invalid("Select a private key file."))?;
            Some(LoginKey::File { path, passphrase_ref })
        }
        other => other,
    })
}

#[tauri::command]
pub async fn host_update(w: WebviewWindow, st: S<'_>, host_id: String, patch: HostPatch) -> AppResult<()> {
    data_window(&w)?;
    if patch.port == 0 {
        return Err(AppError::invalid("Invalid port."));
    }
    let hostname = match patch.hostname.filter(|h| !h.trim().is_empty()) {
        // Display only (never connected to): the name as typed, see `check_display_name`.
        Some(h) => crate::model::check_display_name(&h)?,
        None => None,
    };
    let username = patch.username.map(|u| u.trim().to_string()).filter(|u| !u.is_empty());
    if let Some(u) = &username {
        validate_username(u)?;
    }
    let label = opt_name(patch.label, "label")?;
    let login_key = match patch.login_key {
        Some(k) => Some(clean_login_key(k)?),
        None => None,
    };
    let forbidden = forbidden_ais(patch.ai.as_ref());
    st.mutate(|s| {
        let sudo = clean_sudo(s, patch.sudo)?;
        let h = s.host(&host_id)?.clone();
        if s.hosts.iter().any(|o| o.id != h.id && o.context_id == h.context_id && o.address == h.address && o.port == patch.port) {
            return Err(AppError::invalid("This host/port already exists in this context."));
        }
        let ai = patch.ai.map(|m| clean_ai_map(s, m));
        let h = s.host_mut(&host_id)?;
        h.port = patch.port;
        h.hostname = hostname;
        h.label = label;
        h.username = username;
        h.sudo = sudo;
        if let Some(k) = login_key {
            h.login_key = k;
        }
        if let Some(m) = ai {
            h.ai = m;
        }
        Ok(())
    })
    .await?;
    st.ai.forbid_on(&st, &host_id, &forbidden);
    Ok(())
}

/// Assistants a host's new AI settings forbid.
pub(super) fn forbidden_ais(m: Option<&BTreeMap<String, AiConfig>>) -> Vec<String> {
    m.map(|m| m.iter().filter(|(_, c)| c.access == AiAccess::Forbidden).map(|(k, _)| k.clone()).collect()).unwrap_or_default()
}

/// Remember the sudo choice made in the connection dialog (explicit user opt-in): whether to
/// become root and how. The learned sudo entry and a rejected login password stay as they are
/// (D42; the dialog does not show them and may hold an older copy).
#[tauri::command]
pub async fn host_set_sudo(w: WebviewWindow, st: S<'_>, host_id: String, sudo: SudoConfig) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        let h = s.host_mut(&host_id)?;
        h.sudo.enabled = sudo.enabled;
        h.sudo.method = sudo.method;
        Ok(())
    })
    .await
}

/// A sudo configuration from an editor: a learned entry must belong to a known password
/// manager; its title is display text.
pub(super) fn clean_sudo(s: &crate::model::State, mut sudo: SudoConfig) -> AppResult<SudoConfig> {
    if let SudoSource::ProviderRef { provider_id, title, .. } = &mut sudo.source {
        if s.provider(provider_id).is_none() {
            return Err(AppError::invalid("Unknown password manager."));
        }
        *title = title.as_ref().map(|t| t.chars().filter(|c| !c.is_control()).take(120).collect());
    }
    sudo.login_rejected = sudo.login_rejected.filter(|r| r.len() <= 600);
    Ok(sudo)
}

#[tauri::command]
pub async fn host_remove(w: WebviewWindow, st: S<'_>, host_id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        s.hosts.retain(|h| h.id != host_id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn host_clear_associations(w: WebviewWindow, st: S<'_>, host_id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        let h = s.host_mut(&host_id)?;
        h.associations.clear();
        h.preferred_reference = None;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn association_confirm(
    w: WebviewWindow,
    st: S<'_>,
    host_id: String,
    provider_id: String,
    credential_ref: String,
    title: Option<String>,
    remember: Option<bool>,
) -> AppResult<()> {
    main_only(&w)?;
    // Display name only: no control characters, bounded length.
    let title = title
        .map(|t| t.chars().filter(|c| !c.is_control()).take(120).collect::<String>().trim().to_string())
        .filter(|t| !t.is_empty());
    st.mutate(|s| {
        let allowed = s.allowed_providers(Some(&s.host(&host_id)?.context_id));
        if !allowed.contains(&provider_id) {
            return Err(AppError::invalid("This password manager is not allowed for this context."));
        }
        let h = s.host_mut(&host_id)?;
        match h.associations.iter_mut().find(|a| a.provider_instance_id == provider_id && a.credential_ref == credential_ref) {
            Some(a) => {
                a.status = AssociationStatus::Confirmed;
                a.last_verified_at = Some(now_secs());
            }
            None => h.associations.push(Association {
                provider_instance_id: provider_id.clone(),
                credential_ref: credential_ref.clone(),
                status: AssociationStatus::Confirmed,
                last_verified_at: Some(now_secs()),
            }),
        }
        // Remembered choice: next connections use it directly (falls back to the search if it fails).
        if remember.unwrap_or(true) {
            h.preferred_reference = Some(CredentialRef { provider_id, credential_ref });
        }
        if title.is_some() {
            h.entry_title = title;
        }
        Ok(())
    })
    .await
}
