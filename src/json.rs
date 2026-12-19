//! JSON helpers over serde_json::Value, mirroring the C# Json class so the port reads the same way.
//! Objects are serde maps, arrays are Vec<Value>; types stay dynamic as in the Python/C# versions.

use once_cell::sync::Lazy;
use serde_json::{Map, Value};
use std::fs;
use std::path::Path;

pub const NULL: Value = Value::Null;
static EMPTY_MAP: Lazy<Map<String, Value>> = Lazy::new(Map::new);

pub fn parse(s: &str) -> Value {
    serde_json::from_str(s.trim()).unwrap_or(Value::Null)
}
pub fn dump(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}
pub fn load(path: &str) -> Value {
    fs::read_to_string(path).ok().map(|s| parse(&s)).unwrap_or(Value::Null)
}
pub fn save(path: &str, v: &Value) {
    if let Some(dir) = Path::new(path).parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(path, dump(v));
}

/// Anything to a string, the way C# Convert.ToString does it (bool -> "True"/"False").
pub fn to_s(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Anything to i64, the way C# Json.ToLong does it.
pub fn to_long(v: &Value) -> i64 {
    match v {
        Value::Null => 0,
        Value::Bool(b) => *b as i64,
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|u| u as i64))
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Value::String(s) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

/// Elements of an array value; empty for anything else (matches Json.Arr).
pub fn arr(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        _ => Vec::new(),
    }
}
pub fn arr_ref(v: &Value) -> &[Value] {
    match v {
        Value::Array(a) => a.as_slice(),
        _ => &[],
    }
}
pub fn obj(v: &Value) -> &Map<String, Value> {
    v.as_object().unwrap_or(&EMPTY_MAP)
}

/// Convenience accessors so `t.g("id")`, `t.s("name")`, `t.b("action")`, `t.long("t")` read like the C#.
pub trait Jx {
    fn g(&self, k: &str) -> &Value;
    fn s(&self, k: &str) -> String;
    fn b(&self, k: &str) -> bool;
    fn long(&self, k: &str) -> i64;
    fn has(&self, k: &str) -> bool;
}
impl Jx for Value {
    fn g(&self, k: &str) -> &Value {
        self.get(k).unwrap_or(&NULL)
    }
    fn s(&self, k: &str) -> String {
        to_s(self.g(k))
    }
    fn b(&self, k: &str) -> bool {
        matches!(self.g(k), Value::Bool(true))
    }
    fn long(&self, k: &str) -> i64 {
        to_long(self.g(k))
    }
    fn has(&self, k: &str) -> bool {
        self.get(k).map(|v| !v.is_null()).unwrap_or(false)
    }
}

/// Build an object Value from (key, value) pairs: obj(&[("k", json!(1))]).
pub fn make(pairs: Vec<(&str, Value)>) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    Value::Object(m)
}
