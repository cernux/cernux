//! Manual connections (profiles).

#[allow(unused_imports)]
use super::*;

#[derive(Deserialize)]
pub struct ProfileInput {
    pub(super) id: Option<String>,
    pub(super) name: String,
    pub(super) context_id: Option<String>,
    pub(super) address: String,
    pub(super) port: u16,
    /// User name and way of logging in. Absent = keep the stored value: a connection may remember
    /// the entry that worked while its editor is open.
    #[serde(default)]
    pub(super) username: Option<String>,
    #[serde(default)]
    pub(super) auth: Option<ProfileAuth>,
    /// Absent = keep the stored value.
    #[serde(default)]
    pub(super) sudo: Option<SudoConfig>,
    /// Absent = keep the stored value; null = forget.
    #[serde(default, deserialize_with = "double_option")]
    pub(super) login_key: Option<Option<LoginKey>>,
    /// Sidebar list (inventory id); None = "Manual connections".
    #[serde(default)]
    pub(super) list_id: Option<String>,
    /// Create a new list with this name and put the connection in it.
    #[serde(default)]
    pub(super) new_list_name: Option<String>,
    /// AI assistants' settings (D43), the changed ones; the others keep theirs.
    #[serde(default)]
    pub(super) ai: Option<BTreeMap<String, AiConfig>>,
}

#[tauri::command]
pub async fn profile_save(w: WebviewWindow, st: S<'_>, input: ProfileInput) -> AppResult<String> {
    data_window(&w)?;
    let name = clean_name(&input.name, "name")?;
    let address = normalize_address(&input.address)?;
    if input.port == 0 {
        return Err(AppError::invalid("Invalid port."));
    }
    let mut input = input;
    let new_list_name = opt_name(input.new_list_name.take(), "list name")?;
    let login_key = match input.login_key.take() {
        Some(k) => Some(clean_login_key(k)?),
        None => None,
    };
    if let Some(ProfileAuth::KeyFile { path, .. }) = &mut input.auth {
        *path = clean_path(path).unwrap_or_default();
        if path.is_empty() || path.chars().any(|c| c.is_control()) {
            return Err(AppError::invalid("Select a private key file."));
        }
    }
    let (id, changes) = st.mutate(|s| {
        let old = match &input.id {
            Some(id) => Some(s.profile(id)?.clone()),
            None => None,
        };
        let auth = input.auth.clone().or_else(|| old.as_ref().map(|o| o.auth.clone())).ok_or_else(|| AppError::invalid("Choose how to log in."))?;
        let username = input.username.as_deref().map(|u| u.trim().to_string()).or_else(|| old.as_ref().map(|o| o.username.clone())).unwrap_or_default();
        // The username may come from the password-manager entry.
        let from_entry = matches!(auth, ProfileAuth::Search | ProfileAuth::ProviderRef { .. });
        if !(username.is_empty() && from_entry) {
            validate_username(&username)?;
        }
        if let Some(c) = &input.context_id {
            if s.context(c).is_none() {
                return Err(AppError::NotFound("context".into()));
            }
        }
        let auth_refs = auth.provider_refs().into_iter().map(|r| &r.provider_id);
        for pid in [
            match &auth {
                ProfileAuth::ProviderRef { provider_id, .. } => Some(provider_id),
                _ => None,
            },
            match input.sudo.as_ref().map(|c| &c.source) {
                Some(SudoSource::ProviderRef { provider_id, .. }) => Some(provider_id),
                _ => None,
            },
        ]
        .into_iter()
        .flatten()
        .chain(auth_refs)
        {
            if s.provider(pid).is_none() {
                return Err(AppError::invalid("Unknown password manager."));
            }
        }
        // List: an existing inventory (the connection takes its context) or a new list.
        let mut context_id = input.context_id.clone();
        let list_id = if let Some(n) = &new_list_name {
            let ctx = match &context_id {
                Some(c) => c.clone(),
                None => match s.contexts.iter().find(|c| c.name == "Default") {
                    Some(c) => c.id.clone(),
                    None => {
                        let id = new_id();
                        s.contexts.push(Context { id: id.clone(), name: "Default".into(), allowed_providers: None });
                        id
                    }
                },
            };
            let id = match s.inventories.iter().find(|i| i.context_id == ctx && &i.name == n) {
                Some(i) => i.id.clone(),
                None => {
                    let id = new_id();
                    let now = now_secs();
                    s.inventories.push(Inventory {
                        id: id.clone(),
                        context_id: ctx.clone(),
                        name: n.clone(),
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
            context_id = Some(ctx);
            Some(id)
        } else if let Some(l) = &input.list_id {
            let inv = s.inventories.iter().find(|i| &i.id == l).ok_or_else(|| AppError::NotFound("list".into()))?;
            context_id = Some(inv.context_id.clone());
            Some(l.clone())
        } else {
            None
        };
        let p = Profile {
            list_id,
            id: input.id.clone().unwrap_or_else(new_id),
            name,
            context_id,
            address,
            port: input.port,
            username,
            auth,
            sudo: match input.sudo.clone() {
                Some(c) => clean_sudo(s, c)?,
                None => old.as_ref().map(|x| x.sudo.clone()).unwrap_or_default(),
            },
            login_key: match &login_key {
                Some(k) => k.clone(),
                None => old.as_ref().and_then(|x| x.login_key.clone()),
            },
            has_saved_password: false,
            save_offer_declined: old.as_ref().is_some_and(|x| x.save_offer_declined),
            ai: BTreeMap::new(),
        };
        // What the assistants may do was decided for a server: on another one only what is
        // forbidden stays, and what was chosen in this very edit.
        let kept = old.as_ref().map(|x| if same_server(x, &p) { x.ai.clone() } else { only_forbidden(&x.ai) }).unwrap_or_default();
        let p = Profile { ai: merged_ai(s, &kept, input.ai.clone().unwrap_or_default()), ..p };
        let id = p.id.clone();
        let changes = ai_changes(old.as_ref().map(|x| &x.ai).unwrap_or(&BTreeMap::new()), &p.ai);
        // A saved password belongs to one server account and to an auth that uses it: another
        // address/port/user, or an auth that never sends it, forgets it (it would otherwise be
        // sent to the new server).
        if old.as_ref().is_some_and(|x| !x.keeps_saved_password(&p)) {
            s.profile_secrets.remove(&id);
        }
        match s.profiles.iter_mut().find(|x| x.id == id) {
            Some(x) => *x = p,
            None if input.id.is_some() => return Err(AppError::NotFound("connection".into())),
            None => s.profiles.push(p),
        }
        Ok((id, changes))
    })
    .await?;
    st.ai.settings_changed(&st, &format!("p:{id}"), &changes);
    Ok(id)
}

/// After a connection: remember the password-manager entry that worked (the login entry of a
/// connection that searches, or the entry of a key's passphrase). Nothing else of the
/// connection changes (its list, sudo and assistants stay as saved).
#[tauri::command]
pub async fn profile_remember_entry(
    w: WebviewWindow,
    st: S<'_>,
    profile_id: String,
    provider_id: String,
    credential_ref: String,
    passphrase: bool,
) -> AppResult<()> {
    main_only(&w)?;
    if credential_ref.is_empty() || credential_ref.len() > 1024 || credential_ref.chars().any(|c| c.is_control()) {
        return Err(AppError::invalid("Invalid entry."));
    }
    st.mutate(|s| remember_entry(s, &profile_id, CredentialRef { provider_id, credential_ref }, passphrase)).await
}

pub(super) fn remember_entry(s: &mut crate::model::State, profile_id: &str, r: CredentialRef, passphrase: bool) -> AppResult<()> {
    let ctx = s.profile(profile_id)?.context_id.clone();
    if !s.allowed_providers(ctx.as_deref()).contains(&r.provider_id) {
        return Err(AppError::invalid("This password manager is not allowed for this connection."));
    }
    let p = s.profiles.iter_mut().find(|p| p.id == profile_id).ok_or_else(|| AppError::NotFound("connection".into()))?;
    let new = match (&p.auth, passphrase) {
        (ProfileAuth::KeyFile { passphrase_ref, .. }, true) if passphrase_ref.as_ref() == Some(&r) => return Ok(()),
        (ProfileAuth::KeyFile { path, entry, .. }, true) => ProfileAuth::KeyFile { path: path.clone(), passphrase_ref: Some(r), entry: entry.clone() },
        (ProfileAuth::ProviderRef { provider_id, credential_ref }, false) if *provider_id == r.provider_id && *credential_ref == r.credential_ref => {
            return Ok(())
        }
        (ProfileAuth::Search | ProfileAuth::ProviderRef { .. }, false) => ProfileAuth::ProviderRef { provider_id: r.provider_id, credential_ref: r.credential_ref },
        // The connection's way of logging in changed meanwhile: nothing to remember.
        _ => return Err(AppError::invalid("This connection no longer uses that kind of entry.")),
    };
    let before = p.clone();
    p.auth = new;
    if !before.keeps_saved_password(p) {
        s.profile_secrets.remove(profile_id);
    }
    Ok(())
}

/// The same machine, as far as the connection says (an address in another context can be another
/// machine).
pub(super) fn same_server(a: &Profile, b: &Profile) -> bool {
    a.address.eq_ignore_ascii_case(&b.address) && a.port == b.port && a.context_id == b.context_id
}

/// The assistants' settings that also hold for another server.
pub(super) fn only_forbidden(m: &BTreeMap<String, AiConfig>) -> BTreeMap<String, AiConfig> {
    m.iter().filter(|(_, c)| c.access == AiAccess::Forbidden).map(|(k, c)| (k.clone(), *c)).collect()
}

#[tauri::command]
pub async fn profile_duplicate(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<String> {
    main_only(&w)?;
    st.mutate(|s| {
        let mut p = s.profile(&id)?.clone();
        p.id = new_id();
        // Usually the start of a connection to another server.
        p.ai = only_forbidden(&p.ai);
        p.name = format!("{} (copy)", p.name).chars().take(120).collect();
        let nid = p.id.clone();
        s.profiles.push(p);
        Ok(nid)
    })
    .await
}

#[tauri::command]
pub async fn profile_delete(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        s.profiles.retain(|p| p.id != id);
        s.profile_secrets.remove(&id);
        Ok(())
    })
    .await
}

/// Save (or forget, with None) the password of a manual connection in Cernux (D34).
#[tauri::command]
pub async fn profile_set_password(w: WebviewWindow, st: S<'_>, id: String, password: Option<String>) -> AppResult<()> {
    data_window(&w)?;
    let password = Sensitive::new(password.unwrap_or_default());
    if password.expose().len() > 4096 {
        return Err(AppError::invalid("Password too long."));
    }
    st.mutate(|s| {
        let p = s.profile(&id)?;
        if password.is_empty() {
            s.profile_secrets.remove(&id);
        } else if !p.auth.uses_saved_password() {
            return Err(AppError::invalid("This connection does not use a saved password."));
        } else {
            s.profile_secrets.insert(id.clone(), ProfileSecret { password: password.expose().to_string() });
        }
        Ok(())
    })
    .await
}

/// The user's answer to "save the password you typed?" (D34): in a password manager (an entry
/// is created and the connection uses it), in Cernux, both, or `never` (not asked again for
/// this connection). Without any target the typed password is just forgotten.
#[tauri::command]
pub async fn password_save(w: WebviewWindow, st: S<'_>, token: String, provider_id: Option<String>, app: bool, never: bool) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let epoch = st.epoch();
    let Some(offer) = st.take_save(&token) else {
        return Err(AppError::NotFound("save offer (expired: use the connection's Edit window)".into()));
    };
    if never {
        return st
            .mutate(|s| {
                s.profiles.iter_mut().find(|p| p.id == offer.profile_id).ok_or_else(|| AppError::NotFound("connection".into()))?.save_offer_declined = true;
                Ok(())
            })
            .await;
    }
    const CHANGED: &str = "The connection was changed meanwhile: save the password from its Edit window.";
    // Never attach the password to another server account (the connection may have been edited,
    // or moved to another context, during the offer).
    let same = move |p: &crate::model::Profile, o: &crate::state::PendingSave| {
        p.context_id == o.context_id && p.address == o.address && p.port == o.port && (p.username.is_empty() || p.username == o.username)
    };
    let mut new_ref: Option<String> = None;
    if let Some(pid) = &provider_id {
        let (allowed, unchanged) = st
            .read(|s| match s.profile(&offer.profile_id) {
                Ok(p) => (s.allowed_providers(p.context_id.as_deref()).contains(pid), same(p, &offer)),
                Err(_) => (false, false),
            })
            .await?;
        if !unchanged {
            return Err(AppError::invalid(CHANGED));
        }
        if !allowed {
            return Err(AppError::invalid("This password manager is not allowed for this connection."));
        }
        let p = st.provider(pid).await?;
        let login = crate::providers::NewLogin {
            title: &offer.title,
            address: &offer.address,
            port: offer.port,
            username: &offer.username,
            password: offer.password.as_str(),
        };
        match p.save_login(&login).await {
            Ok(r) => new_ref = Some(r),
            Err(e) => {
                st.restore_save(&token, offer, epoch);
                return Err(AppError::Other(e));
            }
        }
    }
    st.mutate(move |s| {
        let id = offer.profile_id.clone();
        let p = s.profiles.iter_mut().find(|p| p.id == id).ok_or_else(|| AppError::NotFound("connection".into()))?;
        if !same(p, &offer) {
            return Err(AppError::invalid(CHANGED));
        }
        if let (Some(pid), Some(r)) = (&provider_id, &new_ref) {
            let cref = CredentialRef { provider_id: pid.clone(), credential_ref: r.clone() };
            match &mut p.auth {
                ProfileAuth::KeyFile { entry, .. } | ProfileAuth::Agent { entry, .. } => *entry = Some(cref),
                other => *other = ProfileAuth::ProviderRef { provider_id: pid.clone(), credential_ref: r.clone() },
            }
        } else if app && matches!(p.auth, ProfileAuth::AskPassword | ProfileAuth::Search) {
            p.auth = ProfileAuth::SavedPassword;
        }
        if app {
            // The saved password belongs to this account: without the name, the connection would
            // ask for it each time.
            if p.username.is_empty() {
                p.username = offer.username.clone();
            }
            s.profile_secrets.insert(id, ProfileSecret { password: offer.password.as_str().to_string() });
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn known_host_remove(w: WebviewWindow, st: S<'_>, scope: String, host: String, port: u16) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        s.known_hosts.retain(|k| !(k.scope == scope && k.host == host && k.port == port));
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn agent_identities(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<connect::AgentIdentityView>> {
    data_window(&w)?;
    st.require_unlocked()?;
    connect::agent_identities().await.map(|v| v.into_iter().map(|(_, v)| v).collect()).map_err(AppError::Other)
}
