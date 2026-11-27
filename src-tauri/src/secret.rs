//! Secret string wrapper: zeroized on drop (best effort), redacted in Debug.
//!
//! Note: Rust can still leave copies in freed memory (e.g. after reallocation, in
//! serde buffers or OS pipes). Zeroization is best-effort, as documented in SECURITY.md.

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

#[derive(Clone, Default, Serialize, Deserialize, Zeroize, ZeroizeOnDrop, PartialEq, Eq)]
#[serde(transparent)]
pub struct Sensitive(String);

impl Sensitive {
    pub fn new(s: String) -> Self {
        Sensitive(s)
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Sensitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sensitive(***)")
    }
}

/// Recursively wipe every string inside a JSON value (used on CLI/IPC responses
/// that contain secrets alongside metadata).
pub fn scrub_json(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::String(s) => s.zeroize(),
        serde_json::Value::Array(a) => a.iter_mut().for_each(scrub_json),
        serde_json::Value::Object(o) => o.values_mut().for_each(scrub_json),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_is_redacted() {
        let s = Sensitive::new("hunter2".into());
        assert_eq!(format!("{s:?}"), "Sensitive(***)");
    }

    #[test]
    fn scrub_wipes_nested_strings() {
        let mut v = serde_json::json!({"a": "secret", "b": [{"c": "x"}], "n": 1});
        scrub_json(&mut v);
        assert_eq!(v["a"], "");
        assert_eq!(v["b"][0]["c"], "");
        assert_eq!(v["n"], 1);
    }
}
