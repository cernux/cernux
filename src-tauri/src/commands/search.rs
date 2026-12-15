//! Credential search in the password managers.

#[allow(unused_imports)]
use super::*;

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SearchScope {
    /// Only providers where this host already has usable associations (fallback: all allowed).
    Associated,
    /// Explicit search in every allowed provider.
    AllAllowed,
}

#[derive(Serialize)]
pub struct CandidateView {
    #[serde(flatten)]
    pub(super) candidate: Candidate,
    pub(super) associated: bool,
    pub(super) confirmed: bool,
    pub(super) preferred: bool,
}

#[derive(Serialize)]
pub struct ProviderResult {
    pub(super) provider_id: String,
    pub(super) provider_name: String,
    pub(super) kind: ProviderKind,
    pub(super) state: ProviderState,
    pub(super) complete: bool,
    pub(super) skipped: bool,
    pub(super) message: Option<String>,
    pub(super) action: Option<ProviderAction>,
    pub(super) candidates: Vec<CandidateView>,
}

#[derive(Serialize)]
pub struct SearchResult {
    pub(super) scope_used: &'static str,
    pub(super) complete: bool,
    pub(super) results: Vec<ProviderResult>,
    /// Associations that the queried providers did not return this time.
    pub(super) missing_associations: usize,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SearchTarget {
    Host { host_id: String },
    Address { address: String, context_id: Option<String> },
}

/// Spec §4.1 algorithm: query only associated providers when known; otherwise every
/// allowed provider. Never widens scope silently; partial results are flagged.
#[tauri::command]
pub async fn credentials_search(
    w: WebviewWindow,
    st: S<'_>,
    target: SearchTarget,
    scope: SearchScope,
    skip: Vec<String>,
) -> AppResult<SearchResult> {
    data_window(&w)?;
    let epoch = st.epoch();
    let (host, address, allowed, names) = st
        .read(|s| -> AppResult<_> {
            let (host, address, ctx) = match &target {
                SearchTarget::Host { host_id } => {
                    let h = s.host(host_id)?.clone();
                    let a = h.address.clone();
                    let c = h.context_id.clone();
                    (Some(h), a, Some(c))
                }
                SearchTarget::Address { address, context_id } => (None, normalize_address(address)?, context_id.clone()),
            };
            let allowed = s.allowed_providers(ctx.as_deref());
            let names: std::collections::HashMap<String, (String, ProviderKind)> =
                s.providers.iter().map(|p| (p.id.clone(), (p.name.clone(), p.kind))).collect();
            Ok((host, address, allowed, names))
        })
        .await??;

    let associated: Vec<String> = host
        .as_ref()
        .map(|h| {
            let mut seen = std::collections::HashSet::new();
            h.associations
                .iter()
                .filter(|a| a.is_usable() && allowed.contains(&a.provider_instance_id))
                .map(|a| a.provider_instance_id.clone())
                // Each manager once (it would be searched twice), in order.
                .filter(|p| seen.insert(p.clone()))
                .collect()
        })
        .unwrap_or_default();
    let (scope_used, targets) = if scope == SearchScope::Associated && !associated.is_empty() {
        ("associated", associated)
    } else {
        ("all_allowed", allowed.clone())
    };

    let query = crate::providers::HostQuery { address: address.clone(), port: host.as_ref().map(|h| h.port).unwrap_or(22) };
    let mut set = tokio::task::JoinSet::new();
    let mut results = Vec::new();
    for pid in &targets {
        let (name, kind) = names.get(pid).cloned().unwrap_or_else(|| ("?".into(), ProviderKind::Keepassxc));
        if skip.contains(pid) {
            results.push(ProviderResult {
                provider_id: pid.clone(),
                provider_name: name,
                kind,
                state: ProviderState::Cancelled,
                complete: false,
                skipped: true,
                message: Some("Skipped by you: this search is incomplete.".into()),
                action: None,
                candidates: vec![],
            });
            continue;
        }
        let p = st.provider(pid).await?;
        let q = query.clone();
        let pid = pid.clone();
        set.spawn(async move {
            let out = tokio::time::timeout(std::time::Duration::from_secs(150), p.search(&q))
                .await
                .unwrap_or_else(|_| crate::providers::SearchOutcome::not_ready(ProviderState::Error, "Timed out.", Some(ProviderAction::Retry)));
            (pid, name, kind, out)
        });
    }
    let mut outcomes = Vec::new();
    while let Some(r) = set.join_next().await {
        if let Ok(x) = r {
            outcomes.push(x);
        }
    }
    if st.epoch() != epoch || !st.is_unlocked() {
        return Err(AppError::Locked);
    }

    // Persist references found (all of them, not just the chosen one: A11).
    let mut missing = 0;
    if let Some(h) = &host {
        let found: Vec<(String, String, bool)> = outcomes
            .iter()
            .flat_map(|(pid, _, _, o)| o.candidates.iter().map(move |c| (pid.clone(), c.credential_ref.clone(), o.complete)))
            .collect();
        let complete_ready: Vec<String> =
            outcomes.iter().filter(|(_, _, _, o)| o.complete && o.state == ProviderState::Ready).map(|(p, ..)| p.clone()).collect();
        let hid = h.id.clone();
        missing = st
            .mutate(|s| {
                let h = s.host_mut(&hid)?;
                let now = now_secs();
                for (pid, cref, _) in &found {
                    match h.associations.iter_mut().find(|a| &a.provider_instance_id == pid && &a.credential_ref == cref) {
                        Some(a) => {
                            if a.status != AssociationStatus::Confirmed {
                                a.status = AssociationStatus::Found;
                            }
                            a.last_verified_at = Some(now);
                        }
                        None => h.associations.push(Association {
                            provider_instance_id: pid.clone(),
                            credential_ref: cref.clone(),
                            status: AssociationStatus::Found,
                            last_verified_at: Some(now),
                        }),
                    }
                }
                // Associated refs not returned by a provider that answered completely are
                // flagged NotMatching (never deleted; the user decides).
                let mut missing = 0;
                for a in h.associations.iter_mut() {
                    if complete_ready.contains(&a.provider_instance_id)
                        && a.is_usable()
                        && !found.iter().any(|(p, c, _)| p == &a.provider_instance_id && c == &a.credential_ref)
                    {
                        a.status = AssociationStatus::NotMatching;
                        missing += 1;
                    }
                }
                Ok(missing)
            })
            .await?;
    }
    let host_now = match &host {
        Some(h) => Some(st.read(|s| s.host(&h.id).cloned()).await??),
        None => None,
    };
    for (pid, name, kind, o) in outcomes {
        let candidates = o
            .candidates
            .into_iter()
            .map(|c| {
                let a = host_now
                    .as_ref()
                    .and_then(|h| h.associations.iter().find(|a| a.provider_instance_id == pid && a.credential_ref == c.credential_ref));
                let preferred = host_now
                    .as_ref()
                    .and_then(|h| h.preferred_reference.as_ref())
                    .is_some_and(|r| r.provider_id == pid && r.credential_ref == c.credential_ref);
                CandidateView {
                    associated: a.is_some(),
                    confirmed: a.is_some_and(|a| a.status == AssociationStatus::Confirmed),
                    preferred,
                    candidate: c,
                }
            })
            .collect();
        results.push(ProviderResult {
            provider_id: pid,
            provider_name: name,
            kind,
            state: o.state,
            complete: o.complete,
            skipped: false,
            message: o.message,
            action: o.action,
            candidates,
        });
    }
    results.sort_by(|a, b| a.provider_name.cmp(&b.provider_name));
    let complete = scope_used == "all_allowed" && results.iter().all(|r| r.complete);
    Ok(SearchResult { scope_used, complete, results, missing_associations: missing })
}
