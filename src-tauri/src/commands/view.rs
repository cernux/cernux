//! What the interface shows (no secrets, no address lists).

#[allow(unused_imports)]
use super::*;

#[derive(Serialize)]
pub struct ProviderView {
    #[serde(flatten)]
    pub(super) inst: ProviderInstance,
    pub(super) has_api_key: bool,
    pub(super) has_master_password: bool,
    pub(super) paired_databases: usize,
}

#[derive(Serialize)]
pub struct StateView {
    pub(super) contexts: Vec<Context>,
    pub(super) inventories: Vec<Inventory>,
    pub(super) hosts: Vec<Host>,
    pub(super) profiles: Vec<Profile>,
    pub(super) providers: Vec<ProviderView>,
    pub(super) known_hosts: Vec<KnownHostKey>,
    pub(super) settings: Settings,
    pub(super) recent: Vec<String>,
    pub(super) collapsed: Vec<String>,
    pub(super) window_mode: bool,
    /// Registered AI assistants (their keys never: only whether there is one).
    pub(super) ai_clients: Vec<AiClientView>,
}

#[derive(Serialize)]
pub struct AiClientView {
    #[serde(flatten)]
    pub(super) client: AiClient,
    pub(super) has_key: bool,
}

#[tauri::command]
pub async fn state_get(w: WebviewWindow, st: S<'_>) -> AppResult<StateView> {
    data_window(&w)?;
    st.read(|s| StateView {
        contexts: s.contexts.clone(),
        // The UI gets counts, not the address lists of source files.
        inventories: s.inventories.iter().map(|i| i.view(|id| s.source_secrets.get(id).is_some_and(|t| !t.is_empty()))).collect(),
        hosts: s.hosts.clone(),
        profiles: s
            .profiles
            .iter()
            .map(|p| Profile { has_saved_password: s.profile_secrets.contains_key(&p.id), ..p.clone() })
            .collect(),
        providers: s
            .providers
            .iter()
            .map(|p| {
                let sec = s.provider_secrets.get(&p.id);
                ProviderView {
                    inst: p.clone(),
                    has_api_key: matches!(sec, Some(ProviderSecret::Bitwarden { client_id, client_secret, .. }) if !client_id.is_empty() && !client_secret.is_empty()),
                    has_master_password: matches!(sec, Some(ProviderSecret::Bitwarden { master_password: Some(_), .. })),
                    paired_databases: match sec {
                        Some(ProviderSecret::Keepass { associations }) => associations.len(),
                        _ => 0,
                    },
                }
            })
            .collect(),
        known_hosts: s.known_hosts.clone(),
        settings: s.settings.clone(),
        // Only items that still exist.
        recent: s
            .recent
            .iter()
            .filter(|r| match r.strip_prefix("p:") {
                Some(p) => s.profiles.iter().any(|x| x.id == p),
                None => s.hosts.iter().any(|h| &h.id == *r),
            })
            .cloned()
            .collect(),
        collapsed: s.collapsed.iter().filter(|c| group_id_known(s, c)).cloned().collect(),
        window_mode: s.window_mode,
        ai_clients: s
            .ai_clients
            .iter()
            .map(|c| AiClientView { client: c.clone(), has_key: s.ai_secrets.get(&c.id).is_some_and(|k| !k.is_empty()) })
            .collect(),
    })
    .await
}

/// A sidebar group id: an existing list, or one of the fixed groups.
pub(super) fn group_id_known(s: &crate::model::State, id: &str) -> bool {
    id == "__manual" || id == "__recent" || s.inventories.iter().any(|i| i.id == id)
}

/// Remember which sidebar groups are collapsed (written to the vault immediately).
#[tauri::command]
pub async fn ui_set_collapsed(w: WebviewWindow, st: S<'_>, ids: Vec<String>) -> AppResult<()> {
    main_only(&w)?;
    if ids.len() > 10_000 {
        return Err(AppError::invalid("Too many groups."));
    }
    st.mutate_quiet(|s| {
        let mut keep: Vec<String> = Vec::new();
        for id in ids {
            if group_id_known(s, &id) && !keep.contains(&id) {
                keep.push(id);
            }
        }
        s.collapsed = keep;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn settings_update(w: WebviewWindow, st: S<'_>, settings: Settings) -> AppResult<()> {
    data_window(&w)?;
    settings.validate()?;
    st.mutate(|s| {
        s.settings = settings;
        Ok(())
    })
    .await
}
