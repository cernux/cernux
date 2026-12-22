//! App side of the endpoint (D43): accepts `cernux mcp` bridges and runs their tool calls.
//!
//! Messages are JSON objects, one per line:
//! * bridge → app: `{"type":"hello","protocol":1,"key":"…","client":{"name","version"}}` once
//!   (the key of a registered, enabled assistant: otherwise refused), then
//!   `{"type":"call","id":N,"tool":"...","arguments":{...}}` and `{"type":"cancel","id":N}`;
//! * app → bridge: `{"type":"hello","ok":true,"version":"..."}` (or `ok:false` with `error`),
//!   then `{"type":"result","id":N,"text":"...","is_error":bool}`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::state::AppState;

use super::{defs, endpoint, screen, tools};

const MAX_IN: usize = 256 * 1024;
const UNREGISTERED: &str = "This AI assistant is not registered in Cernux, or its key was replaced. Ask the user to add it in Cernux (Settings, AI assistants) and to set it up with the configuration shown there.";
const MAX_CALLS: usize = 8;
/// Answers waiting for a bridge that does not read them; then no more calls are read from it.
const MAX_QUEUED: usize = 16;

pub(super) async fn listen(st: Arc<AppState>) {
    let mut l = match endpoint::Listener::bind(&st.data_dir) {
        Ok(l) => l,
        Err(e) => {
            st.ai.set_listen_error(Some(format!("Cernux could not listen for AI assistants: {e}")));
            return;
        }
    };
    loop {
        match l.accept().await {
            Ok(stream) => {
                let id = st.ai.new_id();
                let st2 = st.clone();
                let h = tokio::spawn(async move {
                    serve(&st2, stream, id).await;
                    st2.ai.client_gone(id);
                });
                st.ai.add_conn(id, h.abort_handle());
            }
            Err(e) => {
                st.ai.set_listen_error(Some(format!("Listening for AI assistants failed: {e}")));
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

async fn serve(st: &Arc<AppState>, stream: Box<dyn endpoint::Stream>, id: u64) {
    let (r, mut w) = tokio::io::split(stream);
    let mut r = BufReader::new(r);
    let (tx, mut rx) = mpsc::channel::<Value>(MAX_QUEUED);
    let writer = tokio::spawn(async move {
        while let Some(v) = rx.recv().await {
            let mut line = serde_json::to_vec(&v).unwrap_or_default();
            line.push(b'\n');
            if w.write_all(&line).await.is_err() || w.flush().await.is_err() {
                break;
            }
        }
    });
    let hello = match tokio::time::timeout(Duration::from_secs(10), endpoint::read_line(&mut r, MAX_IN)).await {
        Ok(Ok(Some(l))) => serde_json::from_slice::<Value>(&l).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let refuse = |msg: &str| json!({"type": "hello", "ok": false, "error": msg});
    if hello["type"] != "hello" {
        let _ = tx.send(refuse("Expected a hello message.")).await;
    } else if hello["protocol"].as_u64() != Some(defs::PROTOCOL as u64) {
        let _ = tx.send(refuse("This cernux mcp does not match the running Cernux version: set the assistant up again from Cernux's Settings.")).await;
    } else if !st.ai.enabled() {
        let _ = tx.send(refuse("AI assistants are turned off in Cernux (Settings, AI assistants).")).await;
    } else {
        let key = hello["key"].as_str().unwrap_or("").to_string();
        let found = st
            .read(move |s| {
                let c = s.ai_clients.iter().find(|c| s.ai_secrets.get(&c.id).is_some_and(|k| super::same_key(k.expose(), &key)))?;
                Some((c.id.clone(), c.name.clone(), c.enabled))
            })
            .await;
        match found {
            Err(_) => {
                let _ = tx.send(refuse("Cernux is locked. Ask the user to unlock it, then try again.")).await;
            }
            Ok(None) => {
                let _ = tx.send(refuse(UNREGISTERED)).await;
            }
            Ok(Some((_, _, false))) => {
                let _ = tx.send(refuse("This AI assistant is turned off in Cernux (Settings, AI assistants).")).await;
            }
            Ok(Some((ai, ai_name, true))) => {
                let name = hello["client"]["name"].as_str().unwrap_or("");
                let version = hello["client"]["version"].as_str().unwrap_or("");
                let declared = screen::clean_display(format!("{name} {version}").trim(), 60);
                st.ai.register_client(id, &ai, &ai_name, &declared);
                let _ = tx.send(json!({"type": "hello", "ok": true, "version": env!("CARGO_PKG_VERSION")})).await;
                run_calls(st, &mut r, &tx, id).await;
            }
        }
    }
    drop(tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
}

async fn run_calls<R: tokio::io::AsyncBufRead + Unpin>(st: &Arc<AppState>, r: &mut R, tx: &mpsc::Sender<Value>, client: u64) {
    let calls: Arc<Mutex<HashMap<u64, tokio::task::AbortHandle>>> = Arc::default();
    // Calls end with the connection, also when it is aborted (assistant turned off, removed, new
    // key, AI assistants off): nothing is sent for it afterwards.
    struct AbortAll(Arc<Mutex<HashMap<u64, tokio::task::AbortHandle>>>);
    impl Drop for AbortAll {
        fn drop(&mut self) {
            for (_, h) in self.0.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                h.abort();
            }
        }
    }
    let _abort_all = AbortAll(calls.clone());
    while let Ok(Some(line)) = endpoint::read_line(r, MAX_IN).await {
        let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
        let Some(cid) = v["id"].as_u64() else { continue };
        match v["type"].as_str() {
            Some("call") => {
                let (busy, known) = {
                    let map = calls.lock().unwrap_or_else(|e| e.into_inner());
                    (map.len() >= MAX_CALLS, map.contains_key(&cid))
                };
                // An id in use: it would take the place of the call that runs, which could then
                // be neither counted nor stopped (`cernux mcp` never does it).
                if known {
                    continue;
                }
                if busy {
                    let _ = tx.send(json!({"type": "result", "id": cid, "text": "Too many calls at once: wait for the others.", "is_error": true})).await;
                    continue;
                }
                let tool = v["tool"].as_str().unwrap_or("").to_string();
                let args = v.get("arguments").cloned().unwrap_or(Value::Null);
                let (st2, tx2, calls2) = (st.clone(), tx.clone(), calls.clone());
                let mut map = calls.lock().unwrap_or_else(|e| e.into_inner());
                let h = tokio::spawn(async move {
                    let out = tools::call(&st2, client, &tool, &args).await;
                    let room = tx2.reserve().await;
                    calls2.lock().unwrap_or_else(|e| e.into_inner()).remove(&cid);
                    if let Ok(room) = room {
                        room.send(json!({"type": "result", "id": cid, "text": out.text, "is_error": out.is_error}));
                    }
                });
                map.insert(cid, h.abort_handle());
            }
            Some("cancel") => {
                if let Some(h) = calls.lock().unwrap_or_else(|e| e.into_inner()).remove(&cid) {
                    h.abort();
                }
            }
            _ => {}
        }
    }
}
