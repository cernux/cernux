//! SSH tunnels: local port forwarding, `ssh -L` (D52).
//!
//! Each tunnel has its own SSH connection and does not need a terminal. It listens on 127.0.0.1
//! only and hands every connection to the server, which reaches the destination. A tunnel is
//! started without asking anything (`Ctx::quiet`): what needs the user (a password to type, a
//! server key to confirm) makes it "needs you", and the main window's normal connection dialogs
//! do the rest when the user asks for it.
//!
//! The local port stays taken while a lost connection is tried again: another program must not
//! get the traffic meant for the tunnel meanwhile. Locking keeps tunnels as it keeps terminals
//! (unless "disconnect on lock"); one that drops while locked waits for the unlock.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::Handle;
use serde::Serialize;
use tauri::Emitter;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};

use crate::error::{AppError, AppResult};
use crate::model::Tunnel;
use crate::ssh::connect::{self, ClientHandler, Target};
use crate::state::AppState;

/// Between two tries of a server that does not answer (as terminals, D50).
#[cfg(not(test))]
const RETRY: Duration = Duration::from_secs(30);
#[cfg(test)]
const RETRY: Duration = Duration::from_secs(1);
/// Longest the server may take to reach the destination.
const OPEN_LIMIT: Duration = Duration::from_secs(30);
const STOP_LIMIT: Duration = Duration::from_secs(3);
/// Connections open at the same time through one tunnel.
const MAX_CONNECTIONS: usize = 256;

pub type Conn = Handle<ClientHandler>;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Stopped,
    Connecting,
    Active,
    /// The connection was lost or the server does not answer: tried again by itself.
    Reconnecting,
    /// Something only the user can answer.
    NeedsYou,
    Failed,
}

impl Phase {
    fn live(self) -> bool {
        matches!(self, Phase::Connecting | Phase::Active | Phase::Reconnecting)
    }
}

/// What the Tunnels window shows of one tunnel, besides its settings.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub phase: Phase,
    pub message: Option<String>,
    /// Why the last connection through it did not get to the destination.
    pub problem: Option<String>,
    pub connections: usize,
    /// Needs you: the login was refused, so another one has to be chosen.
    #[serde(skip)]
    pub choose: bool,
}

impl Default for Status {
    fn default() -> Self {
        Status { phase: Phase::Stopped, message: None, problem: None, connections: 0, choose: false }
    }
}

struct Run {
    /// The SSH connection in use (read by the tests).
    #[cfg_attr(not(test), allow(dead_code))]
    conn: Arc<Mutex<Option<Arc<Conn>>>>,
    tunnel: Tunnel,
    /// Tells this run from an earlier one of the same tunnel.
    turn: u64,
    status: Status,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

#[derive(Default)]
pub struct TunnelManager {
    runs: Mutex<HashMap<String, Run>>,
    turns: AtomicU64,
    /// The tunnels that start with Cernux were started (once, after the first unlock).
    autostarted: AtomicBool,
    /// Ended by "disconnect on lock": started again after the unlock.
    resume: Mutex<Vec<String>>,
}

/// The subject naming a host or manual connection ("p:" + id), as in "Recent".
pub fn target_of(subject: &str) -> Target {
    match subject.strip_prefix("p:") {
        Some(id) => Target::Profile { profile_id: id.to_string() },
        None => Target::Host { host_id: subject.to_string() },
    }
}

fn bind_error(e: &std::io::Error, port: u16) -> String {
    match e.kind() {
        std::io::ErrorKind::AddrInUse => format!("Port {port} is already in use on this computer: choose another local port."),
        std::io::ErrorKind::PermissionDenied => format!("This computer does not let Cernux use port {port}: choose another local port, above 1023."),
        _ => format!("Could not listen on 127.0.0.1:{port}: {e}"),
    }
}

async fn listen(port: u16) -> Result<TcpListener, String> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.map_err(|e| bind_error(&e, port))
}

/// `wanted`, or the next port that is free now and not in `taken`. A port only an administrator
/// may use becomes one 8000 above (80 -> 8080, 443 -> 8443).
pub async fn free_port(wanted: u16, taken: &[u16]) -> Option<u16> {
    let mut from = wanted;
    if let Err(e) = TcpListener::bind((Ipv4Addr::LOCALHOST, wanted)).await {
        if e.kind() == std::io::ErrorKind::PermissionDenied && wanted < 1024 {
            from = wanted + 8000;
        }
    }
    for p in from..=from.saturating_add(200) {
        if !taken.contains(&p) && TcpListener::bind((Ipv4Addr::LOCALHOST, p)).await.is_ok() {
            return Some(p);
        }
    }
    None
}

impl TunnelManager {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Run>> {
        self.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self, id: &str) -> Status {
        self.map().get(id).map(|r| r.status.clone()).unwrap_or_default()
    }

    /// Tunnels connected, connecting or trying again.
    pub fn live_count(&self) -> usize {
        self.map().values().filter(|r| r.status.phase.live()).count()
    }

    pub fn is_live(&self, id: &str) -> bool {
        self.map().get(id).is_some_and(|r| r.status.phase.live())
    }

    /// The connection ends under a running tunnel, as when the network drops.
    #[cfg(test)]
    pub async fn drop_connection(&self, id: &str) {
        let c = self.map().get(id).and_then(|r| r.conn.lock().unwrap().clone()).expect("connected");
        let _ = c.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    }

    /// Which running tunnel has this local port, other than `id`.
    fn port_user(&self, port: u16, id: &str) -> Option<String> {
        self.map().values().find(|r| r.tunnel.id != id && r.tunnel.local_port == port && r.status.phase.live()).map(|r| r.tunnel.label())
    }

    async fn listen(&self, t: &Tunnel) -> Result<TcpListener, String> {
        listen(t.local_port).await.map_err(|e| match self.port_user(t.local_port, &t.id) {
            Some(other) => format!("The tunnel \u{201c}{other}\u{201d} is using port {}: stop it, or choose another local port.", t.local_port),
            None => e,
        })
    }

    /// Start a tunnel (nothing when it is running). `manual`: asked by the user now, so whatever
    /// needs an answer is asked at once instead of waiting as "needs you".
    pub async fn start(&self, app: &Arc<AppState>, id: &str, manual: bool) -> AppResult<()> {
        let t = app.read(|s| s.tunnel(id).cloned()).await??;
        self.spawn(app, t, manual, None);
        Ok(())
    }

    /// The connection the user made for this tunnel in the main window.
    pub async fn adopt(&self, app: &Arc<AppState>, id: &str, target: &Target, conn: Conn) -> Result<(), String> {
        let t = app.read(|s| s.tunnel(id).cloned()).await.and_then(|r| r).map_err(|e| e.to_string())?;
        if target_of(&t.target) != *target {
            return Err("This tunnel goes through another server now: start it again.".into());
        }
        self.stop(id).await;
        let listener = self.listen(&t).await?;
        self.spawn(app, t, false, Some((listener, conn)));
        Ok(())
    }

    fn spawn(&self, app: &Arc<AppState>, t: Tunnel, manual: bool, ready: Option<(TcpListener, Conn)>) {
        let mut runs = self.map();
        if runs.get(&t.id).is_some_and(|r| r.status.phase.live()) {
            return;
        }
        let turn = self.turns.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = oneshot::channel();
        let phase = if ready.is_some() { Phase::Active } else { Phase::Connecting };
        let me = Runner { app: app.clone(), id: t.id.clone(), turn };
        let conn = Arc::new(Mutex::new(None));
        let task = tokio::spawn(me.run(t.clone(), manual, ready, rx, conn.clone()));
        runs.insert(t.id.clone(), Run { conn, tunnel: t, turn, status: Status { phase, ..Default::default() }, stop: Some(tx), task: Some(task) });
        drop(runs);
        changed(app);
    }

    /// Stop a tunnel and free its port; connections through it end.
    pub async fn stop(&self, id: &str) {
        let run = self.map().remove(id);
        let Some(mut run) = run else { return };
        if let Some(tx) = run.stop.take() {
            let _ = tx.send(());
        }
        if let Some(mut task) = run.task.take() {
            if tokio::time::timeout(STOP_LIMIT, &mut task).await.is_err() {
                task.abort();
            }
        }
    }

    async fn stop_many(&self, ids: Vec<String>) {
        // Together: each may wait for its server to be told.
        let mut runs: Vec<Run> = {
            let mut m = self.map();
            ids.iter().filter_map(|id| m.remove(id)).collect()
        };
        for r in &mut runs {
            if let Some(tx) = r.stop.take() {
                let _ = tx.send(());
            }
        }
        let limit = tokio::time::Instant::now() + STOP_LIMIT;
        for r in &mut runs {
            if let Some(mut task) = r.task.take() {
                if tokio::time::timeout_at(limit, &mut task).await.is_err() {
                    task.abort();
                }
            }
        }
    }

    pub async fn close_all(&self) {
        let ids = self.map().keys().cloned().collect();
        self.stop_many(ids).await;
        self.resume.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Cernux locked. As terminals: tunnels go on, unless "disconnect on lock".
    pub async fn on_lock(&self, disconnect: bool) {
        if !disconnect {
            return;
        }
        let ids: Vec<String> = self.map().iter().filter(|(_, r)| r.status.phase.live()).map(|(id, _)| id.clone()).collect();
        self.stop_many(ids.clone()).await;
        *self.resume.lock().unwrap_or_else(|e| e.into_inner()) = ids;
    }

    /// Everything was deleted: the next vault is another one.
    pub async fn reset(&self) {
        self.close_all().await;
        self.autostarted.store(false, Ordering::SeqCst);
    }

    /// The data was replaced (a backup restored): a tunnel that is not exactly the same there ends.
    pub async fn keep_only(&self, now: &[Tunnel]) {
        let gone = self.map().iter().filter(|(_, r)| !now.contains(&r.tunnel)).map(|(id, _)| id.clone()).collect();
        self.stop_many(gone).await;
    }

    fn set(&self, app: &Arc<AppState>, id: &str, turn: u64, f: impl FnOnce(&mut Status)) {
        if let Some(r) = self.map().get_mut(id).filter(|r| r.turn == turn) {
            f(&mut r.status);
        }
        changed(app);
    }
}

/// After an unlock: the tunnels that start with Cernux (the first time), and those that
/// "disconnect on lock" ended.
pub async fn after_unlock(app: &Arc<AppState>) {
    let m = &app.tunnels;
    let mut ids = std::mem::take(&mut *m.resume.lock().unwrap_or_else(|e| e.into_inner()));
    if !m.autostarted.swap(true, Ordering::SeqCst) {
        let auto = app.read(|s| s.tunnels.iter().filter(|t| t.autostart).map(|t| t.id.clone()).collect::<Vec<_>>()).await.unwrap_or_default();
        for id in auto {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    for id in ids {
        let _ = m.start(app, &id, false).await;
    }
}

#[derive(Serialize, Clone)]
struct Ask {
    tunnel_id: String,
    choose: bool,
}

/// The main window asks what this tunnel needs, with its normal connection dialogs.
pub fn ask_user(app: &AppState, id: &str) {
    if let Some(a) = app.app.get() {
        crate::show_main(a);
        let _ = a.emit_to("main", "tunnel-connect", Ask { tunnel_id: id.to_string(), choose: app.tunnels.status(id).choose });
    }
}

/// Tell the Tunnels window (no payload: it asks for the list).
pub fn changed(app: &AppState) {
    if let Some(a) = app.app.get() {
        let _ = a.emit("tunnels-changed", ());
    }
}

enum End {
    NeedsYou(String, bool),
    Failed(String),
}

enum NotConnected {
    Locked,
    Unreachable(String),
    NeedsYou(String, bool),
}

struct Runner {
    app: Arc<AppState>,
    id: String,
    turn: u64,
}

impl Runner {
    fn set(&self, f: impl FnOnce(&mut Status)) {
        self.app.tunnels.set(&self.app, &self.id, self.turn, f);
    }

    fn phase(&self, phase: Phase, message: Option<String>) {
        self.set(|s| {
            s.phase = phase;
            s.message = message;
            if phase != Phase::Active {
                s.problem = None;
                s.connections = 0;
            }
        });
    }

    async fn run(self, t: Tunnel, manual: bool, ready: Option<(TcpListener, Conn)>, stop: oneshot::Receiver<()>, conn: Arc<Mutex<Option<Arc<Conn>>>>) {
        // The connection in use is told goodbye however this ends.
        let end = tokio::select! {
            _ = stop => None,
            end = self.work(&t, ready, &conn) => Some(end),
        };
        let last = conn.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(c) = last {
            let _ = tokio::time::timeout(Duration::from_secs(2), c.disconnect(russh::Disconnect::ByApplication, "", "en")).await;
        }
        match end {
            None => changed(&self.app),
            Some(End::Failed(m)) => self.phase(Phase::Failed, Some(m)),
            Some(End::NeedsYou(m, choose)) => {
                self.set(|s| *s = Status { phase: Phase::NeedsYou, message: Some(m), choose, ..Default::default() });
                if manual {
                    ask_user(&self.app, &self.id);
                }
            }
        }
    }

    async fn work(&self, t: &Tunnel, ready: Option<(TcpListener, Conn)>, slot: &Mutex<Option<Arc<Conn>>>) -> End {
        let (listener, mut first) = match ready {
            Some((l, c)) => (l, Some(c)),
            None => match self.app.tunnels.listen(t).await {
                Ok(l) => (l, None),
                Err(m) => return End::Failed(m),
            },
        };
        let mut again = true;
        loop {
            again = self.app.read(|s| s.settings.reconnect_dropped).await.unwrap_or(again);
            let conn = match first.take() {
                Some(c) => c,
                None => match refusing(&listener, self.connect(t)).await {
                    Ok(c) => c,
                    Err(NotConnected::NeedsYou(m, choose)) => return End::NeedsYou(m, choose),
                    Err(NotConnected::Locked) => {
                        self.phase(Phase::Reconnecting, Some("Connects again once Cernux is unlocked.".into()));
                        refusing(&listener, async {
                            while !self.app.is_unlocked() {
                                tokio::time::sleep(Duration::from_secs(1)).await;
                            }
                        })
                        .await;
                        continue;
                    }
                    Err(NotConnected::Unreachable(m)) => {
                        self.phase(Phase::Reconnecting, Some(m));
                        refusing(&listener, tokio::time::sleep(RETRY)).await;
                        continue;
                    }
                },
            };
            let conn = Arc::new(conn);
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(conn.clone());
            self.phase(Phase::Active, None);
            self.serve(t, &listener, &conn).await;
            slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            if !again {
                return End::Failed("Connection lost.".into());
            }
            self.phase(Phase::Reconnecting, Some("Connection lost.".into()));
            refusing(&listener, tokio::time::sleep(RETRY)).await;
        }
    }

    async fn connect(&self, t: &Tunnel) -> Result<Conn, NotConnected> {
        let epoch = self.app.epoch();
        if !self.app.is_unlocked() {
            return Err(NotConnected::Locked);
        }
        let r = connect::run_quiet(self.app.clone(), target_of(&t.target), epoch).await;
        // Locked meanwhile: whatever went wrong is because of that.
        if !self.app.is_unlocked() || self.app.epoch() != epoch {
            return Err(NotConnected::Locked);
        }
        r.map_err(|e| match e {
            connect::QuietFail::Unreachable(m) => NotConnected::Unreachable(m),
            connect::QuietFail::Other(m, choose) => NotConnected::NeedsYou(m, choose),
        })
    }

    /// Hand connections to the server until the SSH connection ends.
    async fn serve(&self, t: &Tunnel, listener: &TcpListener, conn: &Arc<Conn>) {
        let mut open: JoinSet<()> = JoinSet::new();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                r = listener.accept(), if open.len() < MAX_CONNECTIONS => match r {
                    Ok((stream, peer)) => {
                        let one = Forward { app: self.app.clone(), id: self.id.clone(), turn: self.turn, conn: conn.clone() };
                        open.spawn(one.run(stream, peer.port(), t.dest_host.clone(), t.dest_port));
                    }
                    // No file descriptors left, for example: not a busy loop.
                    Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                },
                Some(_) = open.join_next() => {}
                _ = tick.tick() => {
                    if conn.is_closed() {
                        return;
                    }
                }
            }
        }
    }
}

/// `fut`, while connections to the tunnel's port are closed at once (the server is not there).
async fn refusing<T>(listener: &TcpListener, fut: impl std::future::Future<Output = T>) -> T {
    tokio::pin!(fut);
    loop {
        tokio::select! {
            r = &mut fut => return r,
            a = listener.accept() => {
                if a.is_err() {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    }
}

struct Forward {
    app: Arc<AppState>,
    id: String,
    turn: u64,
    conn: Arc<Conn>,
}

impl Forward {
    fn set(&self, f: impl FnOnce(&mut Status)) {
        self.app.tunnels.set(&self.app, &self.id, self.turn, f);
    }

    async fn run(self, mut stream: TcpStream, from: u16, host: String, port: u16) {
        let _ = stream.set_nodelay(true);
        let opening = self.conn.channel_open_direct_tcpip(host.clone(), port as u32, "127.0.0.1", from as u32);
        let problem = match tokio::time::timeout(OPEN_LIMIT, opening).await {
            Ok(Ok(channel)) => {
                self.set(|s| {
                    s.problem = None;
                    s.connections += 1;
                });
                // Counted down also when the tunnel is stopped under it.
                struct Count(Forward);
                impl Drop for Count {
                    fn drop(&mut self) {
                        self.0.set(|s| s.connections = s.connections.saturating_sub(1));
                    }
                }
                let _count = Count(self);
                let _ = tokio::io::copy_bidirectional(&mut stream, &mut channel.into_stream()).await;
                return;
            }
            Ok(Err(e)) => open_error(&e, &host, port),
            Err(_) => format!("The server got no answer from {host}:{port}."),
        };
        self.set(|s| s.problem = Some(problem));
    }
}

fn open_error(e: &russh::Error, host: &str, port: u16) -> String {
    use russh::ChannelOpenFailure as F;
    match e {
        russh::Error::ChannelOpenFailure(F::AdministrativelyProhibited) => {
            format!("The server does not allow a tunnel to {host}:{port} (AllowTcpForwarding or PermitOpen in its sshd_config).")
        }
        russh::Error::ChannelOpenFailure(F::ConnectFailed) => format!("The server could not connect to {host}:{port}."),
        e => format!("Could not reach {host}:{port}: {}", crate::ssh::channel_error(e)),
    }
}

/// For errors of commands that name a tunnel.
pub fn not_found() -> AppError {
    AppError::NotFound("tunnel".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_busy_or_taken_port_gives_the_next_one() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let busy = l.local_addr().unwrap().port();
        let got = free_port(busy, &[]).await.unwrap();
        assert!(got > busy);
        assert_ne!(free_port(got, &[got]).await, Some(got), "another tunnel has it");
        let e = listen(busy).await.unwrap_err();
        assert!(e.contains("already in use"), "{e}");
    }

    #[test]
    fn subjects_name_hosts_and_connections() {
        assert_eq!(target_of("p:x"), Target::Profile { profile_id: "x".into() });
        assert_eq!(target_of("x"), Target::Host { host_id: "x".into() });
    }

    #[tokio::test]
    async fn the_port_is_kept_and_refuses_while_the_server_is_away() {
        use tokio::io::AsyncReadExt;
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = l.local_addr().unwrap();
        let client = async {
            let mut c = TcpStream::connect(addr).await.unwrap();
            let mut b = [0u8; 1];
            // Closed (or reset) at once, never left waiting.
            assert!(matches!(c.read(&mut b).await, Ok(0) | Err(_)));
        };
        tokio::time::timeout(Duration::from_secs(5), refusing(&l, client)).await.unwrap();
    }
}
