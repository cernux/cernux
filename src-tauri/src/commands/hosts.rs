//! Hosts.

#[allow(unused_imports)]
use super::*;

#[derive(Deserialize)]
pub struct HostPatch {
    pub(super) port: u16,
    pub(super) hostname: Option<String>,
    pub(super) label: Option<String>,
    pub(super) username: Option<String>,
    /// Absent = keep (a window open for a while must not bring back an older choice).
    #[serde(default)]
    pub(super) sudo: Option<SudoConfig>,
    /// Absent = keep; null = forget; value = set.
    #[serde(default, deserialize_with = "double_option")]
    pub(super) login_key: Option<Option<LoginKey>>,
    /// Password-manager entry used when connecting. Absent = keep; null = none (searched when
    /// connecting); value = this one.
    #[serde(default, deserialize_with = "double_option")]
    pub(super) entry: Option<Option<EntryChoice>>,
    /// AI assistants' settings for this host (D43), the changed ones: the others keep theirs (the
    /// user may answer an assistant's bar while the editor is open).
    #[serde(default)]
    pub(super) ai: Option<BTreeMap<String, AiConfig>>,
}

/// An entry chosen from a search: the reference and its name, never the secret.
#[derive(Deserialize)]
pub struct EntryChoice {
    pub(super) provider_id: String,
    pub(super) credential_ref: String,
    #[serde(default)]
    pub(super) title: Option<String>,
}

/// Display name of an entry: no control characters, bounded length.
fn clean_entry_title(title: Option<String>) -> Option<String> {
    title.map(|t| t.chars().filter(|c| !c.is_control()).take(120).collect::<String>().trim().to_string()).filter(|t| !t.is_empty())
}

/// The entry the next connections to a host use, without a search (`None`: they search).
pub(super) fn set_host_entry(s: &mut crate::model::State, host_id: &str, entry: Option<EntryChoice>) -> AppResult<()> {
    let Some(e) = entry else {
        s.host_mut(host_id)?.preferred_reference = None;
        return Ok(());
    };
    let allowed = s.allowed_providers(Some(&s.host(host_id)?.context_id));
    if !allowed.contains(&e.provider_id) || e.credential_ref.is_empty() {
        return Err(AppError::invalid("This password manager is not allowed for this context."));
    }
    let h = s.host_mut(host_id)?;
    if !h.associations.iter().any(|a| a.provider_instance_id == e.provider_id && a.credential_ref == e.credential_ref) {
        h.associations.push(Association {
            provider_instance_id: e.provider_id.clone(),
            credential_ref: e.credential_ref.clone(),
            status: AssociationStatus::Found,
            last_verified_at: Some(now_secs()),
        });
    }
    // The host is shown with the name of its entry (the old one's would stay: a connection with a
    // chosen entry confirms the name it already has).
    if let Some(t) = clean_entry_title(e.title) {
        h.entry_title = Some(t);
    }
    h.preferred_reference = Some(CredentialRef { provider_id: e.provider_id, credential_ref: e.credential_ref });
    Ok(())
}

/// `stored` with the changes of an editor.
pub(super) fn merged_ai(s: &crate::model::State, stored: &BTreeMap<String, AiConfig>, changes: BTreeMap<String, AiConfig>) -> BTreeMap<String, AiConfig> {
    let mut m = stored.clone();
    m.extend(changes);
    clean_ai_map(s, m)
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
    let changes = st.mutate(|s| {
        let sudo = patch.sudo.map(|c| clean_sudo(s, c)).transpose()?;
        let h = s.host(&host_id)?.clone();
        if s.hosts.iter().any(|o| o.id != h.id && o.context_id == h.context_id && o.address == h.address && o.port == patch.port) {
            return Err(AppError::invalid("This host/port already exists in this context."));
        }
        let ai = patch.ai.map(|m| merged_ai(s, &h.ai, m));
        if let Some(e) = patch.entry {
            set_host_entry(s, &host_id, e)?;
        }
        let h = s.host_mut(&host_id)?;
        h.port = patch.port;
        h.hostname = hostname;
        h.label = label;
        h.username = username;
        if let Some(c) = sudo {
            h.sudo = c;
        }
        if let Some(k) = login_key {
            h.login_key = k;
        }
        let mut changes = Vec::new();
        if let Some(m) = ai {
            changes = ai_changes(&h.ai, &m);
            h.ai = m;
        }
        Ok(changes)
    })
    .await?;
    st.ai.settings_changed(&st, &host_id, &changes);
    Ok(())
}

/// Settings applied once to every host and manual connection of a list (D44). Absent = keep
/// each one's own. Hosts added to the list later are not changed.
#[derive(Deserialize)]
pub struct ListApply {
    /// Become root after login: on or off.
    #[serde(default)]
    pub(super) root: Option<bool>,
    #[serde(default)]
    pub(super) method: Option<SudoMethod>,
    /// Key for key-only servers: null = automatic, value = this key.
    #[serde(default, deserialize_with = "double_option")]
    pub(super) login_key: Option<Option<LoginKey>>,
    /// What each AI assistant may do. "Run without asking" is only set host by host.
    #[serde(default)]
    pub(super) ai: BTreeMap<String, AiAccess>,
}

/// Apply settings to all hosts and manual connections of a list; returns how many changed.
#[tauri::command]
pub async fn inventory_apply(w: WebviewWindow, st: S<'_>, inventory_id: String, mut apply: ListApply) -> AppResult<usize> {
    data_window(&w)?;
    if apply.ai.values().any(|a| *a == AiAccess::Free) {
        return Err(AppError::invalid("\"Run without asking\" is set host by host."));
    }
    apply.login_key = match apply.login_key.take() {
        Some(k) => Some(clean_login_key(k)?),
        None => None,
    };
    let changed = st.mutate(move |s| apply_to_list(s, &inventory_id, &apply)).await?;
    for (subject, changes) in &changed {
        st.ai.settings_changed(&st, subject, changes);
    }
    Ok(changed.len())
}

/// The hosts and manual connections of a list get the chosen settings; returns their subjects
/// ("<host id>" or "p:<profile id>") with the assistants whose settings changed there.
pub(super) fn apply_to_list(s: &mut crate::model::State, inventory_id: &str, a: &ListApply) -> AppResult<Vec<(String, Vec<(String, bool)>)>> {
    if !s.inventories.iter().any(|i| i.id == inventory_id) {
        return Err(AppError::invalid("This list no longer exists."));
    }
    if a.ai.keys().any(|k| !s.ai_clients.iter().any(|c| &c.id == k)) {
        return Err(AppError::invalid("Unknown AI assistant."));
    }
    let one = |sudo: &mut SudoConfig, key: &mut Option<LoginKey>, m: &mut BTreeMap<String, AiConfig>| -> Vec<(String, bool)> {
        let before = m.clone();
        if let Some(r) = a.root {
            sudo.enabled = r;
        }
        if let Some(x) = a.method {
            sudo.method = x;
        }
        if let Some(k) = &a.login_key {
            *key = k.clone();
        }
        for (id, access) in &a.ai {
            let c = m.entry(id.clone()).or_default();
            c.access = *access;
            c.root &= *access != AiAccess::Forbidden;
        }
        m.retain(|_, c| *c != AiConfig::default());
        ai_changes(&before, m)
    };
    let mut subjects = Vec::new();
    for h in s.hosts.iter_mut().filter(|h| h.inventory_ids.iter().any(|i| i == inventory_id)) {
        let changes = one(&mut h.sudo, &mut h.login_key, &mut h.ai);
        subjects.push((h.id.clone(), changes));
    }
    for p in s.profiles.iter_mut().filter(|p| p.list_id.as_deref() == Some(inventory_id)) {
        let changes = one(&mut p.sudo, &mut p.login_key, &mut p.ai);
        subjects.push((format!("p:{}", p.id), changes));
    }
    Ok(subjects)
}

/// Assistants whose settings differ between `old` and `new` (absent = default), with whether
/// they are now Forbidden.
pub(super) fn ai_changes(old: &BTreeMap<String, AiConfig>, new: &BTreeMap<String, AiConfig>) -> Vec<(String, bool)> {
    let keys: std::collections::BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    keys.into_iter()
        .filter_map(|k| {
            let (a, b) = (old.get(k).copied().unwrap_or_default(), new.get(k).copied().unwrap_or_default());
            (a != b).then(|| (k.clone(), b.access == AiAccess::Forbidden))
        })
        .collect()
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
    let title = clean_entry_title(title);
    let remember = remember.unwrap_or(true);
    // Every connection with a remembered entry confirms it again: the vault is written only
    // when something changes (or the confirmation is a day old).
    let (h, p, r, t) = (host_id.clone(), provider_id.clone(), credential_ref.clone(), title.clone());
    let unchanged = st
        .read(move |s| {
            let Ok(host) = s.host(&h) else { return false };
            let pref = CredentialRef { provider_id: p.clone(), credential_ref: r.clone() };
            s.allowed_providers(Some(&host.context_id)).contains(&p)
                && host.associations.iter().any(|a| {
                    a.provider_instance_id == p
                        && a.credential_ref == r
                        && a.status == AssociationStatus::Confirmed
                        && a.last_verified_at.is_some_and(|v| now_secs().saturating_sub(v) < 86_400)
                })
                && (!remember || host.preferred_reference.as_ref() == Some(&pref))
                && (t.is_none() || host.entry_title == t)
        })
        .await?;
    if unchanged {
        return Ok(());
    }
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
        if remember {
            h.preferred_reference = Some(CredentialRef { provider_id, credential_ref });
        }
        if title.is_some() {
            h.entry_title = title;
        }
        Ok(())
    })
    .await
}
