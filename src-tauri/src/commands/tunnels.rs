//! Tunnels (D52) and "start with this computer". Only the main window and the app's own dialog
//! windows; AI assistants have no access to them.

#[allow(unused_imports)]
use super::*;
use crate::tunnels::{self, Status};

#[derive(Serialize)]
pub struct TunnelView {
    #[serde(flatten)]
    tunnel: Tunnel,
    /// Name of the server it goes through; None: it no longer exists.
    server: Option<String>,
    #[serde(flatten)]
    status: Status,
}

#[tauri::command]
pub async fn tunnels_list(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<TunnelView>> {
    data_window(&w)?;
    st.read(|s| {
        s.tunnels
            .iter()
            .map(|t| TunnelView { server: s.subject_name(&t.target), status: st.tunnels.status(&t.id), tunnel: t.clone() })
            .collect()
    })
    .await
}

#[derive(Deserialize)]
pub struct TunnelInput {
    id: Option<String>,
    name: String,
    target: String,
    dest_host: String,
    dest_port: u16,
    local_port: u16,
    autostart: bool,
}

/// Add or change a tunnel. A running one whose server or ports changed is started again.
#[tauri::command]
pub async fn tunnel_save(w: WebviewWindow, st: S<'_>, input: TunnelInput) -> AppResult<String> {
    data_window(&w)?;
    let t = Tunnel {
        id: input.id.clone().unwrap_or_else(new_id),
        name: opt_name(Some(input.name), "name")?.unwrap_or_default(),
        target: input.target,
        dest_host: clean_dest_host(&input.dest_host)?,
        dest_port: input.dest_port,
        local_port: input.local_port,
        autostart: input.autostart,
    };
    t.validate()?;
    let id = t.id.clone();
    let is_new = input.id.is_none();
    let old = st
        .mutate(move |s| {
            if s.subject_name(&t.target).is_none() {
                return Err(AppError::invalid("Choose the server the tunnel goes through."));
            }
            if is_new {
                if s.tunnels.len() >= MAX_TUNNELS {
                    return Err(AppError::invalid("Too many tunnels."));
                }
                s.tunnels.push(t);
                return Ok(None);
            }
            let cur = s.tunnels.iter_mut().find(|x| x.id == t.id).ok_or_else(tunnels::not_found)?;
            let moved = !cur.same_route(&t);
            *cur = t;
            Ok(Some(moved))
        })
        .await?;
    if old == Some(true) {
        let live = st.tunnels.is_live(&id);
        st.tunnels.stop(&id).await;
        if live {
            st.tunnels.start(st.inner(), &id, true).await?;
        }
    }
    tunnels::changed(&st);
    Ok(id)
}

#[tauri::command]
pub async fn tunnel_remove(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        s.tunnels.retain(|t| t.id != id);
        Ok(())
    })
    .await?;
    st.tunnels.stop(&id).await;
    tunnels::changed(&st);
    Ok(())
}

#[tauri::command]
pub async fn tunnel_start(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.tunnels.start(st.inner(), &id, true).await
}

/// "Continue" on a tunnel that needs the user: the main window's connection dialogs.
#[tauri::command]
pub async fn tunnel_answer(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    tunnels::ask_user(&st, &id);
    Ok(())
}

/// Also ends a connection the user is being asked about (its tunnel is then "stopped").
#[tauri::command]
pub async fn tunnel_stop(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    st.tunnels.stop(&id).await;
    tunnels::changed(&st);
    Ok(())
}

/// A local port for a new tunnel: `wanted` when it is free, else the next one.
#[tauri::command]
pub async fn tunnel_free_port(w: WebviewWindow, st: S<'_>, wanted: u16) -> AppResult<Option<u16>> {
    data_window(&w)?;
    let taken: Vec<u16> = st.read(|s| s.tunnels.iter().map(|t| t.local_port).collect()).await?;
    Ok(tunnels::free_port(wanted.max(1), &taken).await)
}

#[tauri::command]
pub async fn autostart_get(w: WebviewWindow) -> AppResult<bool> {
    data_window(&w)?;
    Ok(crate::autostart::enabled())
}

#[tauri::command]
pub async fn autostart_set(w: WebviewWindow, st: S<'_>, on: bool) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    crate::autostart::set(on)
}
