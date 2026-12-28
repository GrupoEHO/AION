use std::collections::BTreeMap;
use std::env;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use aion_ext::{ExtManifest, ExtPlugin, ExtRuntimeError, ExtValue};
use bson::{oid::ObjectId, Bson, DateTime as BsonDateTime, Document};
use futures_util::TryStreamExt;
use mongodb::error::{Error as MongoError, ErrorKind, TRANSIENT_TRANSACTION_ERROR};
use mongodb::options::{
    ClientOptions, CreateIndexOptions, FindOneAndUpdateOptions, FindOptions, IndexOptions,
    ReturnDocument,
};
use mongodb::{Client, ClientSession, Database, IndexModel};
use serde_json::{json, Value};

const MANIFEST_JSON: &str = include_str!("../../../manifests/aion-mongo-1.3.0.json");
const DEFAULT_TIMEOUT_MS: u64 = 15_000;

static SHARED_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

fn shared_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    if let Some(rt) = SHARED_RT.get() {
        return Ok(rt);
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| format!("connection_failed: runtime init failed: {e}"))?;
    let _ = SHARED_RT.set(rt);
    SHARED_RT
        .get()
        .ok_or_else(|| "connection_failed: runtime unavailable".to_string())
}

#[derive(Default)]
struct MongoState {
    /// Connection pool keyed by normalized URI (reused across HTTP requests).
    clients: BTreeMap<String, Client>,
    active_uri: Option<String>,
    active_db: String,
    /// Active multi-document ACID sessions keyed by `tx_id`.
    sessions: BTreeMap<String, Arc<tokio::sync::Mutex<ClientSession>>>,
    next_tx: u64,
}

/// Native Rust `ExtPlugin` for `aion/mongo@1.3.0` speaking MongoDB wire protocol
/// (`mongodb://` and `mongodb+srv://`) directly via the official `mongodb` driver.
pub struct MongoNativePlugin {
    manifest: ExtManifest,
    state: Mutex<MongoState>,
}

impl MongoNativePlugin {
    pub fn new() -> Self {
        let manifest =
            ExtManifest::from_json_str(MANIFEST_JSON).expect("embedded mongo 1.3.0 manifest valid");
        Self {
            manifest,
            state: Mutex::new(MongoState::default()),
        }
    }

    fn resolve_timeout(opts: Option<&Value>) -> Duration {
        let ms = opts
            .and_then(|o| o.get("timeout_ms"))
            .and_then(Value::as_u64)
            .filter(|&v| v > 0)
            .or_else(|| {
                env::var("MONGO_TIMEOUT_MS")
                    .ok()
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .filter(|&v| v > 0)
            })
            .unwrap_or(DEFAULT_TIMEOUT_MS);
        Duration::from_millis(ms)
    }

    fn get_or_connect(&self, uri: &str) -> Result<(Client, String), String> {
        let trimmed = uri.trim();
        if trimmed.is_empty() {
            return Err("connection_failed: empty URI".to_string());
        }
        if !trimmed.starts_with("mongodb://") && !trimmed.starts_with("mongodb+srv://") {
            return Err(format!(
                "connection_failed: expected mongodb:// or mongodb+srv:// URI, got `{trimmed}`"
            ));
        }

        if let Ok(st) = self.state.lock() {
            if let Some(existing) = st.clients.get(trimmed) {
                let db_name = st.active_db.clone();
                return Ok((existing.clone(), db_name));
            }
        }

        let rt = shared_runtime()?;
        let (client, db_name) = rt.block_on(async move {
            let mut opts = ClientOptions::parse(trimmed)
                .await
                .map_err(|e| format!("connection_failed: {e}"))?;
            let db_from_uri = opts
                .default_database
                .clone()
                .or_else(|| env::var("MONGO_DATABASE").ok().filter(|s| !s.trim().is_empty()))
                .unwrap_or_else(|| "aion".to_string());
            opts.connect_timeout = Some(Duration::from_secs(10));
            opts.server_selection_timeout = Some(Duration::from_secs(10));
            let client =
                Client::with_options(opts).map_err(|e| format!("connection_failed: {e}"))?;
            Ok::<_, String>((client, db_from_uri))
        })?;

        if let Ok(mut st) = self.state.lock() {
            st.clients.insert(trimmed.to_string(), client.clone());
            st.active_uri = Some(trimmed.to_string());
            st.active_db = db_name.clone();
        }
        Ok((client, db_name))
    }

    fn active_db(&self) -> Result<(Client, Database), String> {
        let (uri_opt, db_name) = {
            let st = self
                .state
                .lock()
                .map_err(|_| "connection_failed: state lock poisoned".to_string())?;
            (st.active_uri.clone(), st.active_db.clone())
        };
        let uri = uri_opt
            .or_else(|| env::var("MONGO_URI").ok().filter(|s| !s.trim().is_empty()))
            .ok_or_else(|| "connection_failed: not connected".to_string())?;
        let (client, resolved_db) = self.get_or_connect(&uri)?;
        let name = if db_name.is_empty() {
            resolved_db
        } else {
            db_name
        };
        let db = client.database(&name);
        Ok((client, db))
    }

    fn get_session(&self, tx_id: Option<&str>) -> Result<Option<Arc<tokio::sync::Mutex<ClientSession>>>, String> {
        let Some(id) = tx_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let st = self
            .state
            .lock()
            .map_err(|_| "connection_failed: state lock poisoned".to_string())?;
        st.sessions
            .get(id)
            .cloned()
            .map(Some)
            .ok_or_else(|| format!("invalid_query: unknown tx_id `{id}`"))
    }
}

impl Default for MongoNativePlugin {
    fn default() -> Self {
        Self::new()
    }
}

/// Validates queries/updates/pipelines to prevent operator injection:
/// rejects `$where`, `$function`, `$accumulator`, string-valued `$expr`, and invalid `$oid`.
pub fn sanitize_query_value(val: &Value) -> Result<(), String> {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                match k.as_str() {
                    "$where" | "$function" | "$accumulator" => {
                        return Err(format!("invalid_query: forbidden operator `{k}`"));
                    }
                    "$expr" => {
                        if v.is_string() {
                            return Err(
                                "invalid_query: `$expr` must be a structured object, not a string"
                                    .to_string(),
                            );
                        }
                        sanitize_query_value(v)?;
                    }
                    "$oid" => {
                        let s = v.as_str().ok_or_else(|| {
                            "invalid_query: `$oid` must be a 24-char hex string".to_string()
                        })?;
                        ObjectId::parse_str(s)
                            .map_err(|_| format!("invalid_query: invalid ObjectId `{s}`"))?;
                    }
                    _ => sanitize_query_value(v)?,
                }
            }
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                sanitize_query_value(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Converts JSON / ExtJSON v2 into native BSON while preserving `ObjectId`, `DateTime`,
/// `i32`/`i64`/`f64`, `bool`, `null`, arrays, and nested documents.
pub fn json_to_bson(val: &Value) -> Result<Bson, String> {
    match val {
        Value::Null => Ok(Bson::Null),
        Value::Bool(b) => Ok(Bson::Boolean(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32_v) = i32::try_from(i) {
                    Ok(Bson::Int32(i32_v))
                } else {
                    Ok(Bson::Int64(i))
                }
            } else if let Some(f) = n.as_f64() {
                Ok(Bson::Double(f))
            } else {
                Err("invalid_query: unsupported number".to_string())
            }
        }
        Value::String(s) => Ok(Bson::String(s.clone())),
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(json_to_bson(item)?);
            }
            Ok(Bson::Array(out))
        }
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(oid_str) = map.get("$oid").and_then(Value::as_str) {
                    let oid = ObjectId::parse_str(oid_str)
                        .map_err(|_| format!("invalid_query: invalid ObjectId `{oid_str}`"))?;
                    return Ok(Bson::ObjectId(oid));
                }
                if let Some(date_val) = map.get("$date") {
                    if let Some(iso) = date_val.as_str() {
                        let dt = BsonDateTime::parse_rfc3339_str(iso)
                            .map_err(|_| format!("invalid_query: invalid ISO date `{iso}`"))?;
                        return Ok(Bson::DateTime(dt));
                    }
                    if let Some(ms) = date_val.as_i64() {
                        return Ok(Bson::DateTime(BsonDateTime::from_millis(ms)));
                    }
                    if let Some(ms) = date_val
                        .get("$numberLong")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<i64>().ok())
                    {
                        return Ok(Bson::DateTime(BsonDateTime::from_millis(ms)));
                    }
                }
                if let Some(s) = map.get("$numberLong").and_then(Value::as_str) {
                    let n = s
                        .parse::<i64>()
                        .map_err(|_| format!("invalid_query: invalid $numberLong `{s}`"))?;
                    return Ok(Bson::Int64(n));
                }
                if let Some(s) = map.get("$numberInt").and_then(Value::as_str) {
                    let n = s
                        .parse::<i32>()
                        .map_err(|_| format!("invalid_query: invalid $numberInt `{s}`"))?;
                    return Ok(Bson::Int32(n));
                }
            }
            let mut doc = Document::new();
            for (k, v) in map {
                doc.insert(k.clone(), json_to_bson(v)?);
            }
            Ok(Bson::Document(doc))
        }
    }
}

fn json_to_doc(val: &Value) -> Result<Document, String> {
    sanitize_query_value(val)?;
    match json_to_bson(val)? {
        Bson::Document(d) => Ok(d),
        _ => Err("invalid_query: expected document object".to_string()),
    }
}

/// Converts native BSON back to ExtJSON v2 (`$oid`, `$date`, primitives, arrays, objects).
pub fn bson_to_json(val: &Bson) -> Value {
    match val {
        Bson::Null | Bson::Undefined => Value::Null,
        Bson::Boolean(b) => json!(b),
        Bson::Int32(n) => json!(n),
        Bson::Int64(n) => json!(n),
        Bson::Double(f) => json!(f),
        Bson::String(s) => json!(s),
        Bson::ObjectId(oid) => json!({ "$oid": oid.to_hex() }),
        Bson::DateTime(dt) => match dt.try_to_rfc3339_string() {
            Ok(iso) => json!({ "$date": iso }),
            Err(_) => json!({ "$date": dt.timestamp_millis() }),
        },
        Bson::Array(items) => Value::Array(items.iter().map(bson_to_json).collect()),
        Bson::Document(doc) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in doc {
                obj.insert(k.clone(), bson_to_json(v));
            }
            Value::Object(obj)
        }
        other => other.clone().into_relaxed_extjson(),
    }
}

fn map_mongo_err(err: MongoError) -> String {
    if err.contains_label(TRANSIENT_TRANSACTION_ERROR) {
        return "tx_conflict".to_string();
    }
    match err.kind.as_ref() {
        ErrorKind::Write(mongodb::error::WriteFailure::WriteError(we)) => match we.code {
            11000 => "duplicate_key".to_string(),
            112 | 251 => "tx_conflict".to_string(),
            50 => "timeout".to_string(),
            _ => format!("invalid_query: {}", we.message),
        },
        ErrorKind::Command(ce) => match ce.code {
            11000 => "duplicate_key".to_string(),
            112 | 251 => "tx_conflict".to_string(),
            50 => "timeout".to_string(),
            _ => format!("invalid_query: {}", ce.message),
        },
        ErrorKind::Io(io_err) if io_err.kind() == std::io::ErrorKind::TimedOut => {
            "timeout".to_string()
        }
        ErrorKind::ServerSelection { .. } => "connection_failed".to_string(),
        _ => {
            let msg = err.to_string();
            let lower = msg.to_ascii_lowercase();
            if lower.contains("e11000") || lower.contains("duplicate key") {
                "duplicate_key".to_string()
            } else if lower.contains("writeconflict") || lower.contains("transienttransactionerror") {
                "tx_conflict".to_string()
            } else if lower.contains("timed out") || lower.contains("timeout") {
                "timeout".to_string()
            } else {
                format!("connection_failed: {msg}")
            }
        }
    }
}

fn ext_to_json(v: &ExtValue) -> Value {
    match v {
        ExtValue::I32(n) => json!(n),
        ExtValue::F64(f) => json!(f),
        ExtValue::Str(s) => json!(s),
        ExtValue::Bool(b) => json!(b),
        ExtValue::Bytes(b) => json!({ "$bytes": b }),
        ExtValue::Ts(t) => json!(t),
        ExtValue::List(items) => Value::Array(items.iter().map(ext_to_json).collect()),
        ExtValue::Map(map) => {
            let mut obj = serde_json::Map::new();
            for (k, val) in map {
                obj.insert(k.clone(), ext_to_json(val));
            }
            Value::Object(obj)
        }
        ExtValue::Void => Value::Null,
    }
}

fn json_to_ext(v: &Value) -> ExtValue {
    match v {
        Value::Null => ExtValue::Void,
        Value::Bool(b) => ExtValue::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32_v) = i32::try_from(i) {
                    ExtValue::I32(i32_v)
                } else {
                    ExtValue::Ts(i)
                }
            } else {
                ExtValue::F64(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => ExtValue::Str(s.clone()),
        Value::Array(arr) => ExtValue::List(arr.iter().map(json_to_ext).collect()),
        Value::Object(obj) => {
            let mut map = BTreeMap::new();
            for (k, val) in obj {
                map.insert(k.clone(), json_to_ext(val));
            }
            ExtValue::Map(map)
        }
    }
}

fn arg_str(args: &[ExtValue], idx: usize) -> Result<String, String> {
    match args.get(idx) {
        Some(ExtValue::Str(s)) => Ok(s.clone()),
        _ => Err(format!("invalid_query: missing string argument at {idx}")),
    }
}

fn arg_opt_str(args: &[ExtValue], idx: usize) -> Option<String> {
    match args.get(idx) {
        Some(ExtValue::Str(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

fn arg_json(args: &[ExtValue], idx: usize) -> Value {
    args.get(idx).map(ext_to_json).unwrap_or_else(|| json!({}))
}

impl ExtPlugin for MongoNativePlugin {
    fn manifest(&self) -> &ExtManifest {
        &self.manifest
    }

    fn invoke(&self, fn_name: &str, args: Vec<ExtValue>) -> Result<ExtValue, ExtRuntimeError> {
        let err = |msg: String| ExtRuntimeError::InvocationFailed {
            module_id: self.manifest.id.clone(),
            fn_name: fn_name.to_string(),
            message: msg,
        };

        let result: Result<Value, String> = (|| match fn_name {
            "connect" => {
                let uri = arg_str(&args, 0)?;
                let _ = self.get_or_connect(&uri)?;
                Ok(Value::Null)
            }
            "tx_begin" => {
                let (client, _) = self.active_db()?;
                let rt = shared_runtime()?;
                let mut session = rt
                    .block_on(async { client.start_session().await })
                    .map_err(map_mongo_err)?;
                rt.block_on(async { session.start_transaction().await })
                    .map_err(map_mongo_err)?;
                let mut st = self
                    .state
                    .lock()
                    .map_err(|_| "connection_failed: state lock poisoned".to_string())?;
                st.next_tx += 1;
                let tx_id = format!("tx-{}", st.next_tx);
                st.sessions
                    .insert(tx_id.clone(), Arc::new(tokio::sync::Mutex::new(session)));
                Ok(json!(tx_id))
            }
            "tx_commit" => {
                let tx_id = arg_str(&args, 0)?;
                let sess_arc = {
                    let mut st = self
                        .state
                        .lock()
                        .map_err(|_| "connection_failed: state lock poisoned".to_string())?;
                    st.sessions
                        .remove(&tx_id)
                        .ok_or_else(|| format!("invalid_query: unknown tx_id `{tx_id}`"))?
                };
                let rt = shared_runtime()?;
                rt.block_on(async move {
                    let mut sess = sess_arc.lock().await;
                    sess.commit_transaction().await.map_err(map_mongo_err)
                })?;
                Ok(Value::Null)
            }
            "tx_rollback" => {
                let tx_id = arg_str(&args, 0)?;
                let sess_arc = {
                    let mut st = self
                        .state
                        .lock()
                        .map_err(|_| "connection_failed: state lock poisoned".to_string())?;
                    st.sessions
                        .remove(&tx_id)
                        .ok_or_else(|| format!("invalid_query: unknown tx_id `{tx_id}`"))?
                };
                let rt = shared_runtime()?;
                rt.block_on(async move {
                    let mut sess = sess_arc.lock().await;
                    sess.abort_transaction().await.map_err(map_mongo_err)
                })?;
                Ok(Value::Null)
            }
            "find_one" => {
                let coll_name = arg_str(&args, 0)?;
                let filter = json_to_doc(&arg_json(&args, 1))?;
                let session_opt = self.get_session(arg_opt_str(&args, 2).as_deref())?;
                let (_, db) = self.active_db()?;
                let coll = db.collection::<Document>(&coll_name);
                let rt = shared_runtime()?;
                let tmo = Self::resolve_timeout(None);
                let doc = rt.block_on(async move {
                    tokio::time::timeout(tmo, async {
                        if let Some(sess_arc) = session_opt {
                            let mut sess = sess_arc.lock().await;
                            coll.find_one(filter).session(&mut *sess).await
                        } else {
                            coll.find_one(filter).await
                        }
                    })
                    .await
                    .map_err(|_| "timeout".to_string())?
                    .map_err(map_mongo_err)
                })?;
                match doc {
                    Some(d) => Ok(bson_to_json(&Bson::Document(d))),
                    None => Err("not_found".to_string()),
                }
            }
            "find_many" | "find_many_opts" => {
                let coll_name = arg_str(&args, 0)?;
                let filter = json_to_doc(&arg_json(&args, 1))?;
                let (opts_val, tx_idx) = if fn_name == "find_many_opts" {
                    (arg_json(&args, 2), 3)
                } else {
                    (json!({}), 2)
                };
                let session_opt = self.get_session(arg_opt_str(&args, tx_idx).as_deref())?;
                let mut fopts = FindOptions::default();
                if let Some(sort) = opts_val.get("sort").filter(|v| v.is_object()) {
                    fopts.sort = Some(json_to_doc(sort)?);
                }
                if let Some(proj) = opts_val.get("projection").filter(|v| v.is_object()) {
                    fopts.projection = Some(json_to_doc(proj)?);
                }
                if let Some(limit) = opts_val.get("limit").and_then(Value::as_i64) {
                    fopts.limit = Some(limit);
                }
                if let Some(skip) = opts_val.get("skip").and_then(Value::as_u64) {
                    fopts.skip = Some(skip);
                }
                let tmo = Self::resolve_timeout(Some(&opts_val));
                let (_, db) = self.active_db()?;
                let coll = db.collection::<Document>(&coll_name);
                let rt = shared_runtime()?;
                let docs = rt.block_on(async move {
                    tokio::time::timeout(tmo, async {
                        if let Some(sess_arc) = session_opt {
                            let mut sess = sess_arc.lock().await;
                            let mut cursor = coll
                                .find(filter)
                                .with_options(fopts)
                                .session(&mut *sess)
                                .await
                                .map_err(map_mongo_err)?;
                            let mut out = Vec::new();
                            while let Some(item) = cursor.next(&mut *sess).await {
                                let d = item.map_err(map_mongo_err)?;
                                out.push(bson_to_json(&Bson::Document(d)));
                            }
                            Ok::<_, String>(out)
                        } else {
                            let cursor = coll
                                .find(filter)
                                .with_options(fopts)
                                .await
                                .map_err(map_mongo_err)?;
                            let items: Vec<Document> =
                                cursor.try_collect().await.map_err(map_mongo_err)?;
                            Ok(items
                                .into_iter()
                                .map(|d| bson_to_json(&Bson::Document(d)))
                                .collect())
                        }
                    })
                    .await
                    .map_err(|_| "timeout".to_string())?
                })?;
                Ok(Value::Array(docs))
            }
            "count" => {
                let coll_name = arg_str(&args, 0)?;
                let filter = json_to_doc(&arg_json(&args, 1))?;
                let session_opt = self.get_session(arg_opt_str(&args, 2).as_deref())?;
                let (_, db) = self.active_db()?;
                let coll = db.collection::<Document>(&coll_name);
                let rt = shared_runtime()?;
                let tmo = Self::resolve_timeout(None);
                let count = rt.block_on(async move {
                    tokio::time::timeout(tmo, async {
                        if let Some(sess_arc) = session_opt {
                            let mut sess = sess_arc.lock().await;
                            coll.count_documents(filter).session(&mut *sess).await
                        } else {
                            coll.count_documents(filter).await
                        }
                    })
                    .await
                    .map_err(|_| "timeout".to_string())?
                    .map_err(map_mongo_err)
                })?;
                Ok(json!(count as i64))
            }
            "ins" => {
                let coll_name = arg_str(&args, 0)?;
                let doc = json_to_doc(&arg_json(&args, 1))?;
                let session_opt = self.get_session(arg_opt_str(&args, 2).as_deref())?;
                let (_, db) = self.active_db()?;
                let coll = db.collection::<Document>(&coll_name);
                let rt = shared_runtime()?;
                let tmo = Self::resolve_timeout(None);
                let res = rt.block_on(async move {
                    tokio::time::timeout(tmo, async {
                        if let Some(sess_arc) = session_opt {
                            let mut sess = sess_arc.lock().await;
                            coll.insert_one(doc).session(&mut *sess).await
                        } else {
                            coll.insert_one(doc).await
                        }
                    })
                    .await
                    .map_err(|_| "timeout".to_string())?
                    .map_err(map_mongo_err)
                })?;
                let id_str = match res.inserted_id {
                    Bson::ObjectId(oid) => oid.to_hex(),
                    Bson::String(s) => s,
                    other => other.to_string(),
                };
                Ok(json!({ "id": id_str }))
            }
            "upd" => {
                let coll_name = arg_str(&args, 0)?;
                let filter = json_to_doc(&arg_json(&args, 1))?;
                let update = json_to_doc(&arg_json(&args, 2))?;
                let session_opt = self.get_session(arg_opt_str(&args, 3).as_deref())?;
                let (_, db) = self.active_db()?;
                let coll = db.collection::<Document>(&coll_name);
                let rt = shared_runtime()?;
                let tmo = Self::resolve_timeout(None);
                let res = rt.block_on(async move {
                    tokio::time::timeout(tmo, async {
                        if let Some(sess_arc) = session_opt {
                            let mut sess = sess_arc.lock().await;
                            coll.update_one(filter, update).session(&mut *sess).await
                        } else {
                            coll.update_one(filter, update).await
                        }
                    })
                    .await
                    .map_err(|_| "timeout".to_string())?
                    .map_err(map_mongo_err)
                })?;
                if res.matched_count == 0 && res.upserted_id.is_none() {
                    return Err("not_found".to_string());
                }
                let mut out = json!({
                    "matched": res.matched_count as i32,
                    "modified": res.modified_count as i32
                });
                if let Some(uid) = res.upserted_id {
                    out["upserted_id"] = bson_to_json(&uid);
                }
                Ok(out)
            }
            "del" => {
                let coll_name = arg_str(&args, 0)?;
                let filter = json_to_doc(&arg_json(&args, 1))?;
                let session_opt = self.get_session(arg_opt_str(&args, 2).as_deref())?;
                let (_, db) = self.active_db()?;
                let coll = db.collection::<Document>(&coll_name);
                let rt = shared_runtime()?;
                let tmo = Self::resolve_timeout(None);
                let res = rt.block_on(async move {
                    tokio::time::timeout(tmo, async {
                        if let Some(sess_arc) = session_opt {
                            let mut sess = sess_arc.lock().await;
                            coll.delete_many(filter).session(&mut *sess).await
                        } else {
                            coll.delete_many(filter).await
                        }
                    })
                    .await
                    .map_err(|_| "timeout".to_string())?
                    .map_err(map_mongo_err)
                })?;
                Ok(json!(res.deleted_count as i32))
            }
            "find_one_and_update" => {
                let coll_name = arg_str(&args, 0)?;
                let filter = json_to_doc(&arg_json(&args, 1))?;
                let update = json_to_doc(&arg_json(&args, 2))?;
                let opts_val = arg_json(&args, 3);
                let session_opt = self.get_session(arg_opt_str(&args, 4).as_deref())?;

                let mut fopts = FindOneAndUpdateOptions::default();
                fopts.upsert = opts_val.get("upsert").and_then(Value::as_bool);
                fopts.return_document = match opts_val.get("return_document").and_then(Value::as_str)
                {
                    Some("before") => Some(ReturnDocument::Before),
                    Some("after") | None => Some(ReturnDocument::After),
                    Some(other) => {
                        return Err(format!(
                            "invalid_query: return_document must be \"before\" or \"after\", got `{other}`"
                        ));
                    }
                };
                if let Some(sort) = opts_val.get("sort").filter(|v| v.is_object()) {
                    fopts.sort = Some(json_to_doc(sort)?);
                }
                if let Some(proj) = opts_val.get("projection").filter(|v| v.is_object()) {
                    fopts.projection = Some(json_to_doc(proj)?);
                }
                let tmo = Self::resolve_timeout(Some(&opts_val));
                let (_, db) = self.active_db()?;
                let coll = db.collection::<Document>(&coll_name);
                let rt = shared_runtime()?;
                let doc = rt.block_on(async move {
                    tokio::time::timeout(tmo, async {
                        if let Some(sess_arc) = session_opt {
                            let mut sess = sess_arc.lock().await;
                            coll.find_one_and_update(filter, update)
                                .with_options(fopts)
                                .session(&mut *sess)
                                .await
                        } else {
                            coll.find_one_and_update(filter, update)
                                .with_options(fopts)
                                .await
                        }
                    })
                    .await
                    .map_err(|_| "timeout".to_string())?
                    .map_err(map_mongo_err)
                })?;
                match doc {
                    Some(d) => Ok(bson_to_json(&Bson::Document(d))),
                    None => Err("not_found".to_string()),
                }
            }
            "bulk_write" => {
                let coll_name = arg_str(&args, 0)?;
                let ops_val = arg_json(&args, 1);
                let ops_arr = ops_val
                    .as_array()
                    .ok_or_else(|| "invalid_query: `ops` must be a list".to_string())?;
                let ordered = match args.get(2) {
                    Some(ExtValue::Bool(b)) => *b,
                    _ => true,
                };
                let session_opt = self.get_session(arg_opt_str(&args, 3).as_deref())?;
                let (_, db) = self.active_db()?;
                let coll = db.collection::<Document>(&coll_name);
                let tmo = Self::resolve_timeout(None);
                let ops_owned = ops_arr.clone();
                let rt = shared_runtime()?;
                let summary = rt.block_on(async move {
                    tokio::time::timeout(tmo, async {
                        let mut inserted = 0i32;
                        let mut matched = 0i32;
                        let mut modified = 0i32;
                        let mut deleted = 0i32;
                        let mut upserted = 0i32;
                        for op in &ops_owned {
                            let res: Result<(), String> = async {
                                if let Some(ins) = op.get("insert_one") {
                                    let doc_val = ins.get("document").unwrap_or(ins);
                                    let doc = json_to_doc(doc_val)?;
                                    if let Some(ref sa) = session_opt {
                                        let mut s = sa.lock().await;
                                        coll.insert_one(doc).session(&mut *s).await.map_err(map_mongo_err)?;
                                    } else {
                                        coll.insert_one(doc).await.map_err(map_mongo_err)?;
                                    }
                                    inserted += 1;
                                } else if let Some(u) = op.get("update_one") {
                                    let filter = json_to_doc(u.get("filter").unwrap_or(&json!({})))?;
                                    let update = json_to_doc(u.get("update").unwrap_or(&json!({})))?;
                                    let upsert = u.get("upsert").and_then(Value::as_bool).unwrap_or(false);
                                    let r = if let Some(ref sa) = session_opt {
                                        let mut s = sa.lock().await;
                                        coll.update_one(filter, update).upsert(upsert).session(&mut *s).await.map_err(map_mongo_err)?
                                    } else {
                                        coll.update_one(filter, update).upsert(upsert).await.map_err(map_mongo_err)?
                                    };
                                    matched += r.matched_count as i32;
                                    modified += r.modified_count as i32;
                                    if r.upserted_id.is_some() {
                                        upserted += 1;
                                    }
                                } else if let Some(del) = op.get("delete_one") {
                                    let filter = json_to_doc(del.get("filter").unwrap_or(&json!({})))?;
                                    let r = if let Some(ref sa) = session_opt {
                                        let mut s = sa.lock().await;
                                        coll.delete_one(filter).session(&mut *s).await.map_err(map_mongo_err)?
                                    } else {
                                        coll.delete_one(filter).await.map_err(map_mongo_err)?
                                    };
                                    deleted += r.deleted_count as i32;
                                } else {
                                    return Err("invalid_query: unsupported bulk op".to_string());
                                }
                                Ok(())
                            }.await;
                            if let Err(e) = res {
                                if ordered {
                                    return Err(e);
                                }
                            }
                        }
                        Ok(json!({
                            "inserted": inserted,
                            "matched": matched,
                            "modified": modified,
                            "deleted": deleted,
                            "upserted": upserted
                        }))
                    })
                    .await
                    .map_err(|_| "timeout".to_string())?
                })?;
                Ok(summary)
            }
            "aggregate" => {
                let coll_name = arg_str(&args, 0)?;
                let pipeline_val = arg_json(&args, 1);
                let stages_raw = pipeline_val
                    .as_array()
                    .ok_or_else(|| "invalid_query: `pipeline` must be a list".to_string())?;
                let mut pipeline = Vec::with_capacity(stages_raw.len());
                for stage in stages_raw {
                    pipeline.push(json_to_doc(stage)?);
                }
                let session_opt = self.get_session(arg_opt_str(&args, 2).as_deref())?;
                let (_, db) = self.active_db()?;
                let coll = db.collection::<Document>(&coll_name);
                let rt = shared_runtime()?;
                let tmo = Self::resolve_timeout(None);
                let docs = rt.block_on(async move {
                    tokio::time::timeout(tmo, async {
                        if let Some(sess_arc) = session_opt {
                            let mut sess = sess_arc.lock().await;
                            let mut cursor = coll
                                .aggregate(pipeline)
                                .session(&mut *sess)
                                .await
                                .map_err(map_mongo_err)?;
                            let mut out = Vec::new();
                            while let Some(item) = cursor.next(&mut *sess).await {
                                let d = item.map_err(map_mongo_err)?;
                                out.push(bson_to_json(&Bson::Document(d)));
                            }
                            Ok::<_, String>(out)
                        } else {
                            let cursor = coll
                                .aggregate(pipeline)
                                .await
                                .map_err(map_mongo_err)?;
                            let items: Vec<Document> =
                                cursor.try_collect().await.map_err(map_mongo_err)?;
                            Ok(items
                                .into_iter()
                                .map(|d| bson_to_json(&Bson::Document(d)))
                                .collect())
                        }
                    })
                    .await
                    .map_err(|_| "timeout".to_string())?
                })?;
                Ok(Value::Array(docs))
            }
            "ensure_index" => {
                let coll_name = arg_str(&args, 0)?;
                let keys_val = arg_json(&args, 1);
                let keys_arr = keys_val
                    .as_array()
                    .ok_or_else(|| "invalid_query: `keys` must be a list".to_string())?;
                let mut keys_doc = Document::new();
                for item in keys_arr {
                    if let Some(obj) = item.as_object() {
                        let f = obj
                            .get("field")
                            .and_then(Value::as_str)
                            .ok_or_else(|| "invalid_query: index key requires `field`".to_string())?;
                        let d = obj
                            .get("dir")
                            .and_then(Value::as_i64)
                            .filter(|&d| d == 1 || d == -1)
                            .ok_or_else(|| "invalid_query: index key `dir` must be 1 or -1".to_string())?;
                        keys_doc.insert(f.to_string(), Bson::Int32(d as i32));
                    } else if let Some(pair) = item.as_array() {
                        if pair.len() != 2 {
                            return Err("invalid_query: index key pair must have [field, dir]".to_string());
                        }
                        let f = pair[0]
                            .as_str()
                            .ok_or_else(|| "invalid_query: index key field must be string".to_string())?;
                        let d = pair[1]
                            .as_i64()
                            .filter(|&d| d == 1 || d == -1)
                            .ok_or_else(|| "invalid_query: index key dir must be 1 or -1".to_string())?;
                        keys_doc.insert(f.to_string(), Bson::Int32(d as i32));
                    } else {
                        return Err("invalid_query: invalid index key".to_string());
                    }
                }
                let opts_val = arg_json(&args, 2);
                sanitize_query_value(&opts_val)?;
                let mut idx_opts = IndexOptions::default();
                idx_opts.name = opts_val.get("name").and_then(Value::as_str).map(ToString::to_string);
                idx_opts.unique = opts_val.get("unique").and_then(Value::as_bool);
                if let Some(pfe) = opts_val
                    .get("partial_filter_expression")
                    .filter(|v| v.is_object())
                {
                    idx_opts.partial_filter_expression = Some(json_to_doc(pfe)?);
                }
                let model = IndexModel::builder()
                    .keys(keys_doc)
                    .options(idx_opts)
                    .build();
                let tmo = Self::resolve_timeout(Some(&opts_val));
                let (_, db) = self.active_db()?;
                let coll = db.collection::<Document>(&coll_name);
                let rt = shared_runtime()?;
                let res = rt.block_on(async move {
                    tokio::time::timeout(
                        tmo,
                        coll.create_index(model)
                            .with_options(CreateIndexOptions::default()),
                    )
                    .await
                    .map_err(|_| "timeout".to_string())?
                    .map_err(map_mongo_err)
                })?;
                Ok(json!(res.index_name))
            }
            other => Err(format!("invalid_query: unknown function `{other}`")),
        })();

        result.map(|v| json_to_ext(&v)).map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extjson_roundtrip_preserves_oid_date_nested_and_primitives() {
        let oid = "507f1f77bcf86cd799439011";
        let input = json!({
            "_id": { "$oid": oid },
            "string_id": oid,
            "date": { "$date": "2026-12-28T12:00:00Z" },
            "seq": 42,
            "amount": 1500.5,
            "posted": true,
            "notes": null,
            "entries": [
                { "account_id": "1101", "debit": 1500.5, "credit": 0.0 }
            ]
        });
        let doc = json_to_doc(&input).unwrap();
        assert!(matches!(doc.get("_id"), Some(Bson::ObjectId(_))));
        assert!(matches!(doc.get("string_id"), Some(Bson::String(_))));
        assert!(matches!(doc.get("date"), Some(Bson::DateTime(_))));
        let back = bson_to_json(&Bson::Document(doc));
        assert_eq!(back["_id"]["$oid"], oid);
        assert_eq!(back["string_id"], oid);
        assert_eq!(back["entries"][0]["account_id"], "1101");
    }

    #[test]
    fn rejects_forbidden_operators_and_invalid_oid() {
        assert!(sanitize_query_value(&json!({ "$where": "this.a == 1" })).is_err());
        assert!(sanitize_query_value(&json!({ "$function": {} })).is_err());
        assert!(sanitize_query_value(&json!({ "$expr": "injected()" })).is_err());
        assert!(sanitize_query_value(&json!({ "_id": { "$oid": "bad" } })).is_err());
        assert!(sanitize_query_value(&json!({ "$expr": { "$eq": ["$a", "$b"] } })).is_ok());
    }
}
