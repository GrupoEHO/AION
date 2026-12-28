pub mod icons;
pub mod manifest;
pub mod registry;
pub mod wasm;
pub mod wit;

pub use icons::*;
pub use manifest::*;
pub use registry::*;
pub use wasm::*;
pub use wit::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn loads_and_validates_mock_manifests() {
        let mongo_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../manifests/aion-mongo-1.2.0.json");
        let auth_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../manifests/aion-firebase-auth-2.0.0.json");

        let mut reg = ExtRegistry::new();
        reg.register_manifest_file(&mongo_path).unwrap();
        reg.register_manifest_file(&auth_path).unwrap();

        let mongo = reg.resolve("aion/mongo", "1.2").unwrap();
        assert_eq!(mongo.ver, "1.2.0");
        assert!(mongo.fns.contains_key("connect"));
        assert!(mongo.fns.contains_key("upd"));

        let auth = reg.resolve("aion/firebase-auth", "2.0").unwrap();
        assert_eq!(auth.ver, "2.0.0");
        assert!(auth.fns.contains_key("verify"));

        let wit = manifest_to_wit(auth);
        assert!(wit.contains("package aion:firebase-auth@2.0.0;"));
        assert!(wit.contains("record auth-user"));
        assert!(wit.contains("verify: func(token: string, project-id: string)"));
    }

    #[test]
    fn rejects_invalid_abi_and_unknown_fields() {
        let bad_abi = r#"{
            "abi": 2,
            "id": "aion/mongo",
            "ver": "1.2.0",
            "caps": ["net"],
            "fns": {}
        }"#;
        assert!(matches!(
            ExtManifest::from_json_str(bad_abi),
            Err(ManifestError::UnsupportedAbi(2))
        ));

        let extra_field = r#"{
            "abi": 1,
            "id": "aion/mongo",
            "ver": "1.2.0",
            "caps": ["net"],
            "unknown_prop": true,
            "fns": {}
        }"#;
        assert!(matches!(
            ExtManifest::from_json_str(extra_field),
            Err(ManifestError::Json(_))
        ));
    }

    #[test]
    fn validates_native_android_camera_and_barcode_manifests() {
        let barcode_json = r#"{
            "abi": 1,
            "id": "aion/barcode",
            "ver": "1.0.0",
            "caps": ["ui", "camera"],
            "types": {
                "BarcodeResult": { "code": "str", "format": "str" }
            },
            "errs": ["E_PERMISSION_DENIED"],
            "fns": {},
            "widgets": {
                "BarcodeScanner": {
                    "args": [
                        { "n": "w", "t": "i32" },
                        { "n": "h", "t": "i32" },
                        { "n": "torch", "t": "bool", "opt": true }
                    ],
                    "events": ["scan", "error"],
                    "event_payloads": {
                        "scan": "@BarcodeResult"
                    }
                }
            },
            "android": {
                "min_sdk": 24,
                "permissions": ["android.permission.CAMERA"],
                "features": [{ "name": "android.hardware.camera.any", "required": false }],
                "dependencies": ["com.google.mlkit:barcode-scanning:17.3.0"],
                "sources": ["android/AionBarcodeScannerView.java"],
                "widget_classes": {
                    "BarcodeScanner": "dev.aion.ext.barcode.AionBarcodeScannerView"
                }
            }
        }"#;
        let m = ExtManifest::from_json_str(barcode_json).unwrap();
        assert!(m.caps.contains(&ExtCapability::Camera));
        assert!(m.android.is_some());

        let bad_traversal = barcode_json.replace(
            "android/AionBarcodeScannerView.java",
            "../evil.java",
        );
        assert!(matches!(
            ExtManifest::from_json_str(&bad_traversal),
            Err(ManifestError::InvalidAndroidSourcePath(_))
        ));
    }

    #[test]
    fn validates_hybrid_client_server_scopes_and_web_ios_android_specs() {
        let hybrid_json = r#"{
            "abi": 1,
            "id": "aion/firebase-auth",
            "ver": "2.2.0",
            "caps": ["net", "env", "crypto", "clock"],
            "types": {
                "AuthSession": { "uid": "str", "id_token": "str" },
                "AuthUser": { "uid": "str", "email": "str" }
            },
            "errs": ["invalid_credentials", "invalid_token"],
            "fns": {
                "sign_in_email": {
                    "args": [
                        { "n": "email", "t": "str" },
                        { "n": "password", "t": "str" },
                        { "n": "api_key", "t": "str" }
                    ],
                    "ret": "@AuthSession",
                    "async": true,
                    "errs": ["invalid_credentials"],
                    "scope": ["client", "server"]
                },
                "verify": {
                    "args": [
                        { "n": "token", "t": "str" },
                        { "n": "project_id", "t": "str" }
                    ],
                    "ret": "@AuthUser",
                    "async": true,
                    "errs": ["invalid_token"],
                    "scope": ["server"]
                }
            },
            "web": {
                "dependencies": { "firebase": "^11.0.0" },
                "sources": ["web/firebase_auth.js"],
                "entry": "web/firebase_auth.js",
                "client_wasm": true
            },
            "android": {
                "min_sdk": 24,
                "dependencies": ["com.google.firebase:firebase-auth:23.1.0"],
                "gradle_plugins": ["com.google.gms.google-services"],
                "config_files": ["google-services.json"],
                "sources": ["android/AionFirebaseAuthService.java"],
                "service_classes": { "default": "dev.aion.ext.firebase.AionFirebaseAuthService" }
            },
            "ios": {
                "min_ios": "15.0",
                "spm_packages": [
                    {
                        "url": "https://github.com/firebase/firebase-ios-sdk.git",
                        "version": "11.0.0",
                        "products": ["FirebaseAuth"]
                    }
                ],
                "sources": ["ios/AionFirebaseAuthService.swift"],
                "resources": ["GoogleService-Info.plist"],
                "service_classes": { "default": "AionFirebaseAuthService" }
            }
        }"#;

        let m = ExtManifest::from_json_str(hybrid_json).unwrap();
        let sign_in = m.fns.get("sign_in_email").unwrap();
        assert!(sign_in.allows_client());
        assert!(sign_in.allows_server());
        let verify = m.fns.get("verify").unwrap();
        assert!(!verify.allows_client());
        assert!(verify.allows_server());
        assert!(m.web.as_ref().unwrap().client_wasm);
        assert_eq!(m.ios.as_ref().unwrap().spm_packages.len(), 1);

        let bad_ios = hybrid_json.replace("ios/AionFirebaseAuthService.swift", "../leak.swift");
        assert!(matches!(
            ExtManifest::from_json_str(&bad_ios),
            Err(ManifestError::InvalidIosSourcePath(_))
        ));
    }

    #[test]
    fn parses_biometrics_manifest_with_capability_and_ios_info_plist() {
        let manifest_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../manifests/aion-biometrics-1.0.0.json");
        let m = ExtManifest::from_file(&manifest_path).expect("parse aion-biometrics manifest");
        assert_eq!(m.id, "aion/biometrics");
        assert_eq!(m.ver, "1.0.0");
        assert!(m.caps.contains(&ExtCapability::Biometrics));
        assert!(m.fns.contains_key("is_available"));
        assert!(m.fns.contains_key("authenticate"));
        let auth = m.fns.get("authenticate").unwrap();
        assert!(auth.allows_client());
        assert!(!auth.allows_server());
        let android = m.android.as_ref().unwrap();
        assert_eq!(android.min_sdk, Some(28));
        assert!(android
            .permissions
            .contains(&"android.permission.USE_BIOMETRIC".to_string()));
        let ios = m.ios.as_ref().unwrap();
        assert!(ios
            .info_plist
            .contains_key("NSFaceIDUsageDescription"));
    }

    #[test]
    fn mongo_1_3_0_wasm_e2e_crud_extjson_tx_indexes_bulk_and_security() {
        use std::collections::BTreeMap;
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use serde_json::{json, Value};

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let manifest_path = root.join("manifests/aion-mongo-1.3.0.json");
        let wasm_path = root.join(
            "plugins/aion-ext-mongo-wasm/target/wasm32-unknown-unknown/release/aion_ext_mongo_wasm.wasm",
        );
        if !wasm_path.is_file() {
            return;
        }

        #[derive(Default)]
        struct MockState {
            collections: BTreeMap<String, Vec<Value>>,
            tx_snapshots: BTreeMap<String, BTreeMap<String, Vec<Value>>>,
            next_tx: u64,
            unique_indexes: BTreeMap<String, Vec<String>>,
            next_conflict: bool,
        }

        let state = Arc::new(Mutex::new(MockState::default()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_state = Arc::clone(&state);

        let _server = std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end;
                loop {
                    let n = match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = pos + 4;
                        break;
                    }
                }
                let header_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let first_line = header_str.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("");
                let content_len = header_str
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let n = match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&tmp[..n]);
                }
                let body_str = String::from_utf8_lossy(&buf[header_end..header_end + content_len]);
                let req: Value = serde_json::from_str(&body_str).unwrap_or(json!({}));

                let matches_filter = |doc: &Value, filter: &Value| -> bool {
                    let Some(fobj) = filter.as_object() else {
                        return true;
                    };
                    for (k, v) in fobj {
                        if doc.get(k) != Some(v) {
                            return false;
                        }
                    }
                    true
                };

                let apply_update = |doc: &mut Value, update: &Value, is_insert: bool| {
                    let Some(uobj) = update.as_object() else { return };
                    let Some(dobj) = doc.as_object_mut() else { return };
                    if is_insert {
                        if let Some(soi) = uobj.get("$setOnInsert").and_then(Value::as_object) {
                            for (k, v) in soi {
                                dobj.entry(k.clone()).or_insert_with(|| v.clone());
                            }
                        }
                    }
                    if let Some(set) = uobj.get("$set").and_then(Value::as_object) {
                        for (k, v) in set {
                            dobj.insert(k.clone(), v.clone());
                        }
                    }
                    if let Some(inc) = uobj.get("$inc").and_then(Value::as_object) {
                        for (k, v) in inc {
                            let cur = dobj.get(k).and_then(Value::as_i64).unwrap_or(0);
                            let delta = v.as_i64().unwrap_or(0);
                            dobj.insert(k.clone(), json!(cur + delta));
                        }
                    }
                    if let Some(unset) = uobj.get("$unset").and_then(Value::as_object) {
                        for k in unset.keys() {
                            dobj.remove(k);
                        }
                    }
                };

                let (status, resp_body) = {
                    let mut st = server_state.lock().unwrap();
                    let action = path.strip_prefix("/action/").unwrap_or("");
                    let coll = req.get("collection").and_then(Value::as_str).unwrap_or("").to_string();

                    if st.next_conflict && action != "txRollback" {
                        st.next_conflict = false;
                        (
                            409,
                            json!({"error": "WriteConflict", "code": 112}),
                        )
                    } else {
                        match action {
                            "txBegin" => {
                                st.next_tx += 1;
                                let tx_id = format!("tx-{}", st.next_tx);
                                let snap = st.collections.clone();
                                st.tx_snapshots.insert(tx_id.clone(), snap);
                                (200, json!({ "txId": tx_id }))
                            }
                            "txCommit" => {
                                let tx_id = req.get("txId").and_then(Value::as_str).unwrap_or("");
                                st.tx_snapshots.remove(tx_id);
                                (200, json!({ "ok": true }))
                            }
                            "txRollback" => {
                                let tx_id = req.get("txId").and_then(Value::as_str).unwrap_or("");
                                if let Some(snap) = st.tx_snapshots.remove(tx_id) {
                                    st.collections = snap;
                                }
                                (200, json!({ "ok": true }))
                            }
                            "ensureIndex" => {
                                let unique = req.get("unique").and_then(Value::as_bool).unwrap_or(false);
                                let name = req
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("idx_auto")
                                    .to_string();
                                if unique {
                                    if let Some(keys) = req.get("keys").and_then(Value::as_array) {
                                        let fields: Vec<String> = keys
                                            .iter()
                                            .filter_map(|k| k.get("field").and_then(Value::as_str).map(ToString::to_string))
                                            .collect();
                                        st.unique_indexes.insert(coll.clone(), fields);
                                    }
                                }
                                (200, json!({ "name": name }))
                            }
                            "insertOne" => {
                                let doc = req.get("document").cloned().unwrap_or(json!({}));
                                let dup = if let Some(ufields) = st.unique_indexes.get(&coll) {
                                    st.collections
                                        .get(&coll)
                                        .map(|docs| {
                                            docs.iter().any(|existing| {
                                                ufields.iter().all(|f| existing.get(f) == doc.get(f))
                                            })
                                        })
                                        .unwrap_or(false)
                                } else {
                                    false
                                };
                                if dup {
                                    (409, json!({"error": "E11000 duplicate key error", "code": 11000}))
                                } else {
                                    let id = doc.get("_id").cloned().unwrap_or(json!("gen-1"));
                                    st.collections.entry(coll).or_default().push(doc);
                                    (200, json!({ "insertedId": id }))
                                }
                            }
                            "findOne" => {
                                let filter = req.get("filter").cloned().unwrap_or(json!({}));
                                let found = st
                                    .collections
                                    .get(&coll)
                                    .and_then(|docs| docs.iter().find(|d| matches_filter(d, &filter)))
                                    .cloned();
                                (200, json!({ "document": found }))
                            }
                            "find" => {
                                let filter = req.get("filter").cloned().unwrap_or(json!({}));
                                let mut docs: Vec<Value> = st
                                    .collections
                                    .get(&coll)
                                    .map(|ds| ds.iter().filter(|d| matches_filter(d, &filter)).cloned().collect())
                                    .unwrap_or_default();
                                if let Some(sort) = req.get("sort").and_then(Value::as_object) {
                                    if let Some((field, dir)) = sort.iter().next() {
                                        let asc = dir.as_i64().unwrap_or(1) >= 0;
                                        docs.sort_by(|a, b| {
                                            let av = a.get(field).and_then(Value::as_i64).unwrap_or(0);
                                            let bv = b.get(field).and_then(Value::as_i64).unwrap_or(0);
                                            if asc { av.cmp(&bv) } else { bv.cmp(&av) }
                                        });
                                    }
                                }
                                let skip = req.get("skip").and_then(Value::as_u64).unwrap_or(0) as usize;
                                let limit = req.get("limit").and_then(Value::as_u64).map(|l| l as usize);
                                let iter = docs.into_iter().skip(skip);
                                let mut paged: Vec<Value> = match limit {
                                    Some(l) => iter.take(l).collect(),
                                    None => iter.collect(),
                                };
                                if let Some(proj) = req.get("projection").and_then(Value::as_object) {
                                    for doc in &mut paged {
                                        if let Some(obj) = doc.as_object_mut() {
                                            let keep: Vec<String> = proj
                                                .iter()
                                                .filter(|(_, v)| v.as_i64() == Some(1))
                                                .map(|(k, _)| k.clone())
                                                .collect();
                                            if !keep.is_empty() {
                                                obj.retain(|k, _| k == "_id" || keep.contains(k));
                                            }
                                        }
                                    }
                                }
                                (200, json!({ "documents": paged }))
                            }
                            "count" => {
                                let filter = req.get("filter").cloned().unwrap_or(json!({}));
                                let c = st
                                    .collections
                                    .get(&coll)
                                    .map(|ds| ds.iter().filter(|d| matches_filter(d, &filter)).count())
                                    .unwrap_or(0);
                                (200, json!({ "count": c }))
                            }
                            "updateOne" => {
                                let filter = req.get("filter").cloned().unwrap_or(json!({}));
                                let update = req.get("update").cloned().unwrap_or(json!({}));
                                let docs = st.collections.entry(coll).or_default();
                                if let Some(d) = docs.iter_mut().find(|d| matches_filter(d, &filter)) {
                                    apply_update(d, &update, false);
                                    (200, json!({ "matchedCount": 1, "modifiedCount": 1 }))
                                } else {
                                    (200, json!({ "matchedCount": 0, "modifiedCount": 0 }))
                                }
                            }
                            "findOneAndUpdate" => {
                                let filter = req.get("filter").cloned().unwrap_or(json!({}));
                                let update = req.get("update").cloned().unwrap_or(json!({}));
                                let upsert = req.get("upsert").and_then(Value::as_bool).unwrap_or(false);
                                let ret_after = req.get("returnDocument").and_then(Value::as_str) != Some("before");
                                let docs = st.collections.entry(coll).or_default();
                                if let Some(d) = docs.iter_mut().find(|d| matches_filter(d, &filter)) {
                                    let before = d.clone();
                                    apply_update(d, &update, false);
                                    let out = if ret_after { d.clone() } else { before };
                                    (200, json!({ "document": out }))
                                } else if upsert {
                                    let mut new_doc = filter.clone();
                                    apply_update(&mut new_doc, &update, true);
                                    let out = if ret_after { new_doc.clone() } else { Value::Null };
                                    docs.push(new_doc);
                                    (200, json!({ "document": out }))
                                } else {
                                    (200, json!({ "document": Value::Null }))
                                }
                            }
                            "deleteMany" => {
                                let filter = req.get("filter").cloned().unwrap_or(json!({}));
                                let docs = st.collections.entry(coll).or_default();
                                let before = docs.len();
                                docs.retain(|d| !matches_filter(d, &filter));
                                (200, json!({ "deletedCount": before - docs.len() }))
                            }
                            "bulkWrite" => {
                                let ops = req.get("ops").and_then(Value::as_array).cloned().unwrap_or_default();
                                let mut inserted = 0;
                                let mut matched = 0;
                                let mut modified = 0;
                                let mut deleted = 0;
                                let mut upserted = 0;
                                let docs = st.collections.entry(coll).or_default();
                                for op in ops {
                                    if let Some(doc) = op.get("insert_one").and_then(|o| o.get("document")) {
                                        docs.push(doc.clone());
                                        inserted += 1;
                                    } else if let Some(u) = op.get("update_one") {
                                        let filter = u.get("filter").cloned().unwrap_or(json!({}));
                                        let update = u.get("update").cloned().unwrap_or(json!({}));
                                        let upsert = u.get("upsert").and_then(Value::as_bool).unwrap_or(false);
                                        if let Some(d) = docs.iter_mut().find(|d| matches_filter(d, &filter)) {
                                            apply_update(d, &update, false);
                                            matched += 1;
                                            modified += 1;
                                        } else if upsert {
                                            let mut nd = filter.clone();
                                            apply_update(&mut nd, &update, true);
                                            docs.push(nd);
                                            upserted += 1;
                                        }
                                    } else if let Some(del) = op.get("delete_one") {
                                        let filter = del.get("filter").cloned().unwrap_or(json!({}));
                                        if let Some(pos) = docs.iter().position(|d| matches_filter(d, &filter)) {
                                            docs.remove(pos);
                                            deleted += 1;
                                        }
                                    }
                                }
                                (
                                    200,
                                    json!({
                                        "insertedCount": inserted,
                                        "matchedCount": matched,
                                        "modifiedCount": modified,
                                        "deletedCount": deleted,
                                        "upsertedCount": upserted
                                    }),
                                )
                            }
                            "aggregate" => {
                                let docs = st.collections.get(&coll).cloned().unwrap_or_default();
                                (200, json!({ "documents": docs }))
                            }
                            _ => (404, json!({"error": "unknown action"})),
                        }
                    }
                };

                let resp_str = resp_body.to_string();
                let http_resp = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_str}",
                    resp_str.len()
                );
                let _ = stream.write_all(http_resp.as_bytes());
            }
        });

        let plugin = WasmExtPlugin::from_files(&manifest_path, &wasm_path).unwrap();
        let url = format!("http://{addr}");

        // 1. connect rejects non-HTTP URI, accepts HTTP URI
        assert!(plugin
            .invoke("connect", vec![ExtValue::Str("ftp://bad".into())])
            .is_err());
        plugin
            .invoke("connect", vec![ExtValue::Str(url)])
            .unwrap();

        // 2. ObjectId vs hex string _id + nested accounting entries + Date + bool + f64 + null
        let oid_hex = "507f1f77bcf86cd799439011";
        let doc_oid = json_to_ext_value(&json!({
            "_id": { "$oid": oid_hex },
            "folio": "POL-001",
            "seq": 1,
            "posted": true,
            "total": 1500.5,
            "notes": null,
            "date": { "$date": "2026-12-28T00:00:00Z" },
            "entries": [
                { "account_id": "1101", "debit": 1500.5, "credit": 0.0, "description": "Cargo" },
                { "account_id": "4101", "debit": 0.0, "credit": 1500.5, "description": "Abono" }
            ]
        }));
        let doc_str = json_to_ext_value(&json!({
            "_id": oid_hex,
            "folio": "POL-002",
            "seq": 2
        }));
        plugin
            .invoke("ins", vec![ExtValue::Str("journal".into()), doc_oid])
            .unwrap();
        plugin
            .invoke("ins", vec![ExtValue::Str("journal".into()), doc_str])
            .unwrap();

        // Querying by ObjectId must return POL-001, NOT POL-002
        let found_oid = ext_value_to_json(
            &plugin
                .invoke(
                    "find_one",
                    vec![
                        ExtValue::Str("journal".into()),
                        json_to_ext_value(&json!({ "_id": { "$oid": oid_hex } })),
                    ],
                )
                .unwrap(),
        );
        assert_eq!(found_oid["folio"], "POL-001");
        assert_eq!(found_oid["entries"][0]["account_id"], "1101");

        // Querying by string must return POL-002, NOT POL-001
        let found_str = ext_value_to_json(
            &plugin
                .invoke(
                    "find_one",
                    vec![
                        ExtValue::Str("journal".into()),
                        json_to_ext_value(&json!({ "_id": oid_hex })),
                    ],
                )
                .unwrap(),
        );
        assert_eq!(found_str["folio"], "POL-002");

        // 3. find_many_opts (sort desc, limit 1, skip 0, projection)
        let paged = ext_value_to_json(
            &plugin
                .invoke(
                    "find_many_opts",
                    vec![
                        ExtValue::Str("journal".into()),
                        json_to_ext_value(&json!({})),
                        json_to_ext_value(&json!({
                            "sort": { "seq": -1 },
                            "limit": 1,
                            "skip": 0,
                            "projection": { "folio": 1 }
                        })),
                    ],
                )
                .unwrap(),
        );
        assert_eq!(paged.as_array().unwrap().len(), 1);
        assert_eq!(paged[0]["folio"], "POL-002");
        assert!(paged[0].get("seq").is_none());

        // 4. count
        let cnt = plugin
            .invoke(
                "count",
                vec![ExtValue::Str("journal".into()), json_to_ext_value(&json!({}))],
            )
            .unwrap();
        assert_eq!(cnt, ExtValue::I32(2));

        // 5. find_one_and_update ($inc + $setOnInsert + $set + $unset + upsert + return_document: after)
        let c1 = ext_value_to_json(
            &plugin
                .invoke(
                    "find_one_and_update",
                    vec![
                        ExtValue::Str("counters".into()),
                        json_to_ext_value(&json!({ "_id": "poliza_2026" })),
                        json_to_ext_value(&json!({
                            "$inc": { "seq": 1 },
                            "$setOnInsert": { "created": true },
                            "$set": { "temp": "remove-me" }
                        })),
                        json_to_ext_value(&json!({ "upsert": true, "return_document": "after" })),
                    ],
                )
                .unwrap(),
        );
        assert_eq!(c1["seq"], 1);
        assert_eq!(c1["created"], true);

        let c2 = ext_value_to_json(
            &plugin
                .invoke(
                    "find_one_and_update",
                    vec![
                        ExtValue::Str("counters".into()),
                        json_to_ext_value(&json!({ "_id": "poliza_2026" })),
                        json_to_ext_value(&json!({ "$inc": { "seq": 1 }, "$unset": { "temp": "" } })),
                        json_to_ext_value(&json!({ "upsert": true, "return_document": "after" })),
                    ],
                )
                .unwrap(),
        );
        assert_eq!(c2["seq"], 2);
        assert!(c2.get("temp").is_none());

        // 6. bulk_write (idempotent update_one + insert_one + delete_one)
        let bulk = ext_value_to_json(
            &plugin
                .invoke(
                    "bulk_write",
                    vec![
                        ExtValue::Str("accounts".into()),
                        json_to_ext_value(&json!([
                            {
                                "update_one": {
                                    "filter": { "_id": "1101" },
                                    "update": { "$setOnInsert": { "name": "Bancos" } },
                                    "upsert": true
                                }
                            },
                            { "insert_one": { "document": { "_id": "tmp", "name": "Tmp" } } },
                            { "delete_one": { "filter": { "_id": "tmp" } } }
                        ])),
                        ExtValue::Bool(true),
                    ],
                )
                .unwrap(),
        );
        assert_eq!(bulk["upserted"], 1);
        assert_eq!(bulk["inserted"], 1);
        assert_eq!(bulk["deleted"], 1);

        // 7. ensure_index + duplicate_key (E11000)
        let idx_name = plugin
            .invoke(
                "ensure_index",
                vec![
                    ExtValue::Str("accounts".into()),
                    json_to_ext_value(&json!([{ "field": "_id", "dir": 1 }])),
                    json_to_ext_value(&json!({ "name": "ux_account_id", "unique": true })),
                ],
            )
            .unwrap();
        assert_eq!(idx_name, ExtValue::Str("ux_account_id".into()));

        let dup_err = plugin
            .invoke(
                "ins",
                vec![
                    ExtValue::Str("accounts".into()),
                    json_to_ext_value(&json!({ "_id": "1101", "name": "Duplicate" })),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(dup_err.contains("duplicate_key"), "got: {dup_err}");

        // 8. Transactions: real rollback + commit + tx_conflict
        let ExtValue::Str(tx_id) = plugin.invoke("tx_begin", vec![]).unwrap() else {
            panic!("expected tx_id str");
        };
        plugin
            .invoke(
                "ins",
                vec![
                    ExtValue::Str("accounts".into()),
                    json_to_ext_value(&json!({ "_id": "9999", "name": "RolledBack" })),
                    ExtValue::Str(tx_id.clone()),
                ],
            )
            .unwrap();
        plugin
            .invoke("tx_rollback", vec![ExtValue::Str(tx_id)])
            .unwrap();
        let after_rb = plugin
            .invoke(
                "find_one",
                vec![
                    ExtValue::Str("accounts".into()),
                    json_to_ext_value(&json!({ "_id": "9999" })),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(after_rb.contains("not_found"), "rollback failed, got: {after_rb}");

        // Simulate WriteConflict -> tx_conflict
        state.lock().unwrap().next_conflict = true;
        let conflict_err = plugin
            .invoke(
                "find_one",
                vec![
                    ExtValue::Str("accounts".into()),
                    json_to_ext_value(&json!({ "_id": "1101" })),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(conflict_err.contains("tx_conflict"), "got: {conflict_err}");

        // 9. Security: reject $where, string $expr, invalid $oid
        let where_err = plugin
            .invoke(
                "find_many",
                vec![
                    ExtValue::Str("accounts".into()),
                    json_to_ext_value(&json!({ "$where": "this.a == 1" })),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(where_err.contains("invalid_query"), "got: {where_err}");

        let expr_err = plugin
            .invoke(
                "find_many",
                vec![
                    ExtValue::Str("accounts".into()),
                    json_to_ext_value(&json!({ "$expr": "injected()" })),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(expr_err.contains("invalid_query"), "got: {expr_err}");

        let oid_err = plugin
            .invoke(
                "find_one",
                vec![
                    ExtValue::Str("accounts".into()),
                    json_to_ext_value(&json!({ "_id": { "$oid": "not-hex" } })),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(oid_err.contains("invalid_query"), "got: {oid_err}");
    }
}
