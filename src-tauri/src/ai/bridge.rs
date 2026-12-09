//! `cernux mcp` (D43): the MCP server an AI assistant (Claude Code, Cursor...) starts. It speaks
//! MCP (JSON-RPC 2.0, one message per line) on stdin/stdout, answers the handshake and the tool
//! list by itself (so the assistant sees Cernux's tools even while the app is closed) and
//! forwards each tool call to the running app over the local endpoint (endpoint.rs), connecting
//! when needed. The assistant's registration key (environment variable `CERNUX_AI_KEY`, from its
//! setup in Cernux) goes with the handshake. A new connection is a new client for the app: it
//! asks the user again for each session.

use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::sync::oneshot;

use super::{defs, endpoint};

const MAX_LINE: usize = 1024 * 1024;
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const NOT_RUNNING: &str = "Cernux is not running, or AI assistants are turned off in it. Ask the user to open Cernux, unlock it and turn on Settings › AI assistants > \"Allow AI assistants to connect\".";
/// The assistant's registration key (from its setup instructions in Cernux).
pub const KEY_ENV: &str = "CERNUX_AI_KEY";

type Reply = (String, bool);

struct AppConn {
    w: tokio::sync::Mutex<tokio::io::WriteHalf<Box<dyn endpoint::Stream>>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Reply>>>,
    alive: AtomicBool,
}

impl AppConn {
    async fn send(&self, v: &Value) -> bool {
        let mut line = serde_json::to_vec(v).unwrap_or_default();
        line.push(b'\n');
        let mut w = self.w.lock().await;
        w.write_all(&line).await.is_ok() && w.flush().await.is_ok()
    }

    fn fail_all(&self, why: &str) {
        self.alive.store(false, Ordering::SeqCst);
        for (_, tx) in self.pending.lock().unwrap_or_else(|e| e.into_inner()).drain() {
            let _ = tx.send((why.to_string(), true));
        }
    }
}

struct Bridge {
    out: std::sync::mpsc::Sender<String>,
    key: String,
    conn: tokio::sync::Mutex<Option<Arc<AppConn>>>,
    client: Mutex<Value>,
    /// JSON-RPC request id (as text) -> forwarded call id.
    inflight: Mutex<HashMap<String, u64>>,
    next: AtomicU64,
}

/// Entry point: returns the process exit code.
pub fn run() -> i32 {
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(_) => return 1,
    };
    let (out_tx, out_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let stdout = std::io::stdout();
        let mut o = stdout.lock();
        for line in out_rx {
            if o.write_all(line.as_bytes()).and_then(|_| o.write_all(b"\n")).and_then(|_| o.flush()).is_err() {
                break;
            }
        }
    });
    let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut r = stdin.lock();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match (&mut r).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) if buf.len() > MAX_LINE && buf.last() != Some(&b'\n') => {
                    // Too long: skip the rest of the line.
                    let mut skip = Vec::new();
                    let _ = r.read_until(b'\n', &mut skip);
                }
                Ok(_) => {
                    if in_tx.send(buf.clone()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let key = std::env::var(KEY_ENV).unwrap_or_default();
    let b = Bridge::new(out_tx, key.trim().to_string());
    rt.block_on(async move {
        while let Some(line) = in_rx.recv().await {
            let text = String::from_utf8_lossy(&line);
            let text = text.trim();
            if !text.is_empty() {
                b.handle(text).await;
            }
        }
        // stdin closed: the assistant ended the session. Let pending answers go out.
        tokio::time::sleep(Duration::from_millis(100)).await;
    });
    0
}

impl Bridge {
    fn new(out: std::sync::mpsc::Sender<String>, key: String) -> Arc<Self> {
        Arc::new(Bridge {
            out,
            key,
            conn: tokio::sync::Mutex::new(None),
            client: Mutex::new(json!({"name": "", "version": ""})),
            inflight: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
        })
    }

    fn emit(&self, v: Value) {
        let _ = self.out.send(v.to_string());
    }

    fn result(&self, id: &Value, result: Value) {
        self.emit(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    fn error(&self, id: &Value, code: i64, message: &str) {
        self.emit(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    }

    async fn handle(self: &Arc<Self>, text: &str) {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return self.error(&Value::Null, -32700, "Parse error");
        };
        let method = v.get("method").and_then(Value::as_str);
        let id = v.get("id").cloned();
        match (method, id) {
            (Some("initialize"), Some(id)) => {
                if let Some(c) = v["params"].get("clientInfo") {
                    *self.client.lock().unwrap_or_else(|e| e.into_inner()) = c.clone();
                }
                let asked = v["params"]["protocolVersion"].as_str().unwrap_or("");
                let version = VERSIONS.iter().find(|x| **x == asked).copied().unwrap_or(VERSIONS[1]);
                self.result(
                    &id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": {"tools": {"listChanged": false}},
                        "serverInfo": {"name": defs::SERVER_NAME, "title": "Cernux", "version": env!("CARGO_PKG_VERSION")},
                        "instructions": defs::INSTRUCTIONS,
                    }),
                );
            }
            (Some("ping"), Some(id)) => self.result(&id, json!({})),
            (Some("tools/list"), Some(id)) => self.result(&id, json!({"tools": defs::tools()})),
            (Some("tools/call"), Some(id)) => {
                let Some(name) = v["params"]["name"].as_str().map(str::to_string) else {
                    return self.error(&id, -32602, "Missing tool name");
                };
                let args = v["params"].get("arguments").cloned().unwrap_or_else(|| json!({}));
                let me = self.clone();
                tokio::spawn(async move {
                    let (text, is_error) = me.call(&id, &name, args).await;
                    me.result(&id, json!({"content": [{"type": "text", "text": text}], "isError": is_error}));
                });
            }
            (Some("notifications/cancelled"), None) => {
                let rid = v["params"]["requestId"].to_string();
                let cid = self.inflight.lock().unwrap_or_else(|e| e.into_inner()).remove(&rid);
                if let Some(cid) = cid {
                    if let Some(c) = self.conn.lock().await.clone() {
                        let tx = c.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&cid);
                        drop(tx);
                        c.send(&json!({"type": "cancel", "id": cid})).await;
                    }
                }
            }
            (Some(_), None) => {} // other notifications
            (Some(_), Some(id)) => self.error(&id, -32601, "Method not found"),
            (None, _) => {} // a response to a request we never send
        }
    }

    /// The connection to the app (opened, with its handshake, when needed).
    async fn connection(&self) -> Result<Arc<AppConn>, String> {
        let mut g = self.conn.lock().await;
        if let Some(c) = g.as_ref().filter(|c| c.alive.load(Ordering::SeqCst)) {
            return Ok(c.clone());
        }
        *g = None;
        let stream = match tokio::time::timeout(Duration::from_secs(3), endpoint::connect()).await {
            Ok(Ok(s)) => s,
            _ => return Err(NOT_RUNNING.into()),
        };
        let (r, w) = tokio::io::split(stream);
        let mut r = BufReader::new(r);
        let c = Arc::new(AppConn { w: tokio::sync::Mutex::new(w), pending: Mutex::new(HashMap::new()), alive: AtomicBool::new(true) });
        let client = self.client.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let hello = json!({"type": "hello", "protocol": defs::PROTOCOL, "key": self.key, "client": {"name": client["name"], "version": client["version"]}});
        if !c.send(&hello).await {
            return Err(NOT_RUNNING.into());
        }
        let answer = match tokio::time::timeout(Duration::from_secs(5), endpoint::read_line(&mut r, MAX_LINE)).await {
            Ok(Ok(Some(l))) => serde_json::from_slice::<Value>(&l).unwrap_or(Value::Null),
            _ => return Err(NOT_RUNNING.into()),
        };
        if answer["ok"] != true {
            return Err(answer["error"].as_str().unwrap_or(NOT_RUNNING).to_string());
        }
        let reader = c.clone();
        tokio::spawn(async move {
            while let Ok(Some(line)) = endpoint::read_line(&mut r, MAX_LINE).await {
                let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
                if v["type"] == "result" {
                    let Some(id) = v["id"].as_u64() else { continue };
                    let tx = reader.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                    if let Some(tx) = tx {
                        let _ = tx.send((v["text"].as_str().unwrap_or("").to_string(), v["is_error"].as_bool().unwrap_or(true)));
                    }
                }
            }
            reader.fail_all("Cernux closed the connection (it was quit, or AI assistants were turned off). Call again to reconnect: the user will be asked again.");
        });
        *g = Some(c.clone());
        Ok(c)
    }

    async fn call(&self, rpc_id: &Value, tool: &str, args: Value) -> Reply {
        let c = match self.connection().await {
            Ok(c) => c,
            Err(e) => return (e, true),
        };
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        c.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
        self.inflight.lock().unwrap_or_else(|e| e.into_inner()).insert(rpc_id.to_string(), id);
        let sent = c.send(&json!({"type": "call", "id": id, "tool": tool, "arguments": args})).await;
        let r = if sent { rx.await.unwrap_or_else(|_| ("Cancelled.".into(), true)) } else { (NOT_RUNNING.into(), true) };
        self.inflight.lock().unwrap_or_else(|e| e.into_inner()).remove(&rpc_id.to_string());
        c.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        r
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::state::AppState;

    async fn next(rx: &std::sync::mpsc::Receiver<String>) -> Value {
        for _ in 0..200 {
            if let Ok(l) = rx.try_recv() {
                return serde_json::from_str(&l).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("no answer from the bridge");
    }

    /// MCP on stdio -> bridge -> socket -> app; what the assistant sees when AI assistants are
    /// off, its key is unknown, it is turned off, or the app is locked.
    #[tokio::test(flavor = "multi_thread")]
    async fn bridge_to_app_round_trip() {
        use crate::model::{AiClient, AiKind};
        use crate::secret::Sensitive;
        let _env = endpoint::ENV_LOCK.lock().await;
        let d = tempfile::tempdir().unwrap();
        let st = Arc::new(AppState::new(d.path().join("data")));
        st.create("bridge test master password".into()).await.unwrap();
        st.ai.init(Arc::downgrade(&st));
        let key = "5a".repeat(32);
        let k2 = key.clone();
        st.mutate(move |s| {
            s.ai_clients.push(AiClient { id: "a1".into(), name: "My Claude".into(), kind: AiKind::ClaudeCode, enabled: true });
            s.ai_secrets.insert("a1".into(), Sensitive::new(k2));
            Ok(())
        })
        .await
        .unwrap();
        std::env::set_var("CERNUX_MCP_SOCKET", d.path().join("data").join("mcp.sock"));
        let (tx, rx) = std::sync::mpsc::channel();
        let b = Bridge::new(tx, key.clone());
        let (tx2, rx2) = std::sync::mpsc::channel();
        let wrong = Bridge::new(tx2, "5b".repeat(32));
        let list = r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"list_sessions","arguments":{}}}"#;
        let text = |v: &Value| v["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();

        // Off: the handshake and the tool list still work; calls explain what to do.
        b.handle(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"claude-code","version":"9.9"}}}"#).await;
        let v = next(&rx).await;
        assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(v["result"]["serverInfo"]["name"], "cernux");
        assert!(v["result"]["capabilities"]["tools"].is_object());
        b.handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).await;
        b.handle(r#"{"jsonrpc":"2.0","id":"two","method":"tools/list"}"#).await;
        let v = next(&rx).await;
        assert_eq!(v["id"], "two");
        assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 11);
        b.handle(list).await;
        let v = next(&rx).await;
        assert_eq!(v["result"]["isError"], true);
        assert!(text(&v).contains("Allow AI assistants to connect"), "{v}");

        // On (saved, so it stays on after an unlock): forwarded to the app, as the registered
        // assistant.
        st.mutate(|s| Ok(s.settings.ai_enabled = true)).await.unwrap();
        st.ai.apply_settings(true);
        tokio::time::sleep(Duration::from_millis(200)).await;
        b.handle(list).await;
        let v = next(&rx).await;
        assert_eq!(v["result"]["isError"], false, "{v}");
        assert!(text(&v).contains("No SSH session is open"), "{v}");
        assert!(st.ai.hub().clients.values().any(|c| c.ai == "a1" && c.name == "My Claude" && c.declared == "claude-code 9.9"));
        // Another key: refused.
        wrong.handle(list).await;
        let v = next(&rx2).await;
        assert!(v["result"]["isError"] == true && text(&v).contains("not registered"), "{v}");

        // Unknown method / tool.
        b.handle(r#"{"jsonrpc":"2.0","id":5,"method":"resources/list"}"#).await;
        assert_eq!(next(&rx).await["error"]["code"], -32601);
        b.handle(r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"rm_rf","arguments":{}}}"#).await;
        assert_eq!(next(&rx).await["result"]["isError"], true);

        // Locked: refused.
        st.lock("test").await;
        b.handle(list).await;
        assert!(text(&next(&rx).await).contains("locked"));
        st.unlock("bridge test master password".into()).await.unwrap();

        // Turned off: its connection ends, and it cannot connect again.
        st.mutate(|s| Ok(s.ai_clients[0].enabled = false)).await.unwrap();
        st.ai.disconnect_ai("a1");
        tokio::time::sleep(Duration::from_millis(200)).await;
        b.handle(list).await;
        let v = next(&rx).await;
        assert!(v["result"]["isError"] == true, "{v}");
        b.handle(list).await;
        let v = next(&rx).await;
        assert!(text(&v).contains("This AI assistant is turned off"), "{v}");
        st.mutate(|s| Ok(s.ai_clients[0].enabled = true)).await.unwrap();

        // All assistants turned off: the connection is closed; nothing listens.
        b.handle(list).await;
        let v = next(&rx).await;
        assert_eq!(v["result"]["isError"], false, "{v}");
        st.ai.apply_settings(false);
        tokio::time::sleep(Duration::from_millis(200)).await;
        b.handle(list).await;
        let v = next(&rx).await;
        assert_eq!(v["result"]["isError"], true, "{v}");
        assert!(!d.path().join("data").join("mcp.sock").exists(), "nothing listens any more");
        std::env::remove_var("CERNUX_MCP_SOCKET");
    }
}
