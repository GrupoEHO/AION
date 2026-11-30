use std::collections::BTreeMap;
use std::sync::Mutex;

use aion_ext::{ExtManifest, ExtPlugin, ExtRuntimeError, ExtValue};
use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{params_from_iter, Connection};

const MANIFEST_JSON: &str = include_str!("../../../manifests/aion-sqlite-1.0.0.json");

/// `ExtPlugin` implementation for `aion/sqlite@1.0.0` backed by `rusqlite` (bundled).
pub struct SqlitePlugin {
    manifest: ExtManifest,
    conn: Mutex<Option<Connection>>,
}

impl SqlitePlugin {
    pub fn new() -> Self {
        let manifest =
            ExtManifest::from_json_str(MANIFEST_JSON).expect("embedded sqlite manifest is valid");
        Self {
            manifest,
            conn: Mutex::new(None),
        }
    }

    fn op_open(&self, path: &str) -> Result<ExtValue, String> {
        let conn = if path == ":memory:" {
            Connection::open_in_memory()
        } else {
            Connection::open(path)
        }
        .map_err(|e| format!("open_failed: {e}"))?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
        *self.conn.lock().expect("sqlite lock poisoned") = Some(conn);
        Ok(ExtValue::Void)
    }

    fn op_exec(&self, sql: &str, params: Vec<ExtValue>) -> Result<ExtValue, String> {
        let guard = self.conn.lock().expect("sqlite lock poisoned");
        let conn = guard.as_ref().ok_or_else(|| "not_connected".to_string())?;
        let sql_params: Vec<SqlValue> = params.iter().map(ext_to_sql).collect();
        let affected = conn
            .execute(sql, params_from_iter(sql_params))
            .map_err(|e| format!("sql_error: {e}"))?;
        Ok(ExtValue::I32(affected as i32))
    }

    fn op_query(&self, sql: &str, params: Vec<ExtValue>) -> Result<ExtValue, String> {
        let guard = self.conn.lock().expect("sqlite lock poisoned");
        let conn = guard.as_ref().ok_or_else(|| "not_connected".to_string())?;
        let sql_params: Vec<SqlValue> = params.iter().map(ext_to_sql).collect();
        let mut stmt = conn.prepare(sql).map_err(|e| format!("sql_error: {e}"))?;
        let col_names: Vec<String> = stmt
            .column_names()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        let rows_iter = stmt
            .query_map(params_from_iter(sql_params), |row| {
                let mut map = BTreeMap::new();
                for (idx, name) in col_names.iter().enumerate() {
                    let val = sql_ref_to_ext(row.get_ref(idx)?);
                    map.insert(name.clone(), val);
                }
                Ok(ExtValue::Map(map))
            })
            .map_err(|e| format!("sql_error: {e}"))?;

        let mut out = Vec::new();
        for row in rows_iter {
            out.push(row.map_err(|e| format!("sql_error: {e}"))?);
        }
        Ok(ExtValue::List(out))
    }

    fn op_query_one(&self, sql: &str, params: Vec<ExtValue>) -> Result<ExtValue, String> {
        let ExtValue::List(mut rows) = self.op_query(sql, params)? else {
            return Err("sql_error".to_string());
        };
        if rows.is_empty() {
            Err("not_found".to_string())
        } else {
            Ok(rows.remove(0))
        }
    }

    fn op_raw_exec(&self, sql: &str) -> Result<ExtValue, String> {
        let guard = self.conn.lock().expect("sqlite lock poisoned");
        let conn = guard.as_ref().ok_or_else(|| "not_connected".to_string())?;
        conn.execute_batch(sql)
            .map_err(|e| format!("sql_error: {e}"))?;
        Ok(ExtValue::Void)
    }
}

impl Default for SqlitePlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtPlugin for SqlitePlugin {
    fn manifest(&self) -> &ExtManifest {
        &self.manifest
    }

    fn invoke(&self, fn_name: &str, args: Vec<ExtValue>) -> Result<ExtValue, ExtRuntimeError> {
        let err = |msg: String| ExtRuntimeError::InvocationFailed {
            module_id: self.manifest.id.clone(),
            fn_name: fn_name.to_string(),
            message: msg,
        };

        match fn_name {
            "open" => {
                let path = arg_str(&args, 0).map_err(err)?;
                self.op_open(&path).map_err(err)
            }
            "exec" => {
                let sql = arg_str(&args, 0).map_err(err)?;
                let params = arg_list(&args, 1);
                self.op_exec(&sql, params).map_err(err)
            }
            "query" => {
                let sql = arg_str(&args, 0).map_err(err)?;
                let params = arg_list(&args, 1);
                self.op_query(&sql, params).map_err(err)
            }
            "query_one" => {
                let sql = arg_str(&args, 0).map_err(err)?;
                let params = arg_list(&args, 1);
                self.op_query_one(&sql, params).map_err(err)
            }
            "tx_begin" => self.op_raw_exec("BEGIN TRANSACTION").map_err(err),
            "tx_commit" => self.op_raw_exec("COMMIT").map_err(err),
            "tx_rollback" => self.op_raw_exec("ROLLBACK").map_err(err),
            other => Err(err(format!("unknown function `{other}`"))),
        }
    }
}

fn arg_str(args: &[ExtValue], idx: usize) -> Result<String, String> {
    match args.get(idx) {
        Some(ExtValue::Str(s)) => Ok(s.clone()),
        _ => Err(format!("missing string argument at index {idx}")),
    }
}

fn arg_list(args: &[ExtValue], idx: usize) -> Vec<ExtValue> {
    match args.get(idx) {
        Some(ExtValue::List(items)) => items.clone(),
        _ => Vec::new(),
    }
}

fn ext_to_sql(v: &ExtValue) -> SqlValue {
    match v {
        ExtValue::I32(n) => SqlValue::Integer(*n as i64),
        ExtValue::F64(f) => SqlValue::Real(*f),
        ExtValue::Str(s) => SqlValue::Text(s.clone()),
        ExtValue::Bool(b) => SqlValue::Integer(if *b { 1 } else { 0 }),
        ExtValue::Bytes(b) => SqlValue::Blob(b.clone()),
        ExtValue::Ts(t) => SqlValue::Integer(*t),
        ExtValue::Void => SqlValue::Null,
        other => SqlValue::Text(format!("{other:?}")),
    }
}

fn sql_ref_to_ext(v: ValueRef<'_>) -> ExtValue {
    match v {
        ValueRef::Null => ExtValue::Void,
        ValueRef::Integer(i) => {
            if let Ok(i32v) = i32::try_from(i) {
                ExtValue::I32(i32v)
            } else {
                ExtValue::F64(i as f64)
            }
        }
        ValueRef::Real(f) => ExtValue::F64(f),
        ValueRef::Text(bytes) => ExtValue::Str(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(b) => ExtValue::Bytes(b.to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_in_memory_crud_and_transactions() {
        let plugin = SqlitePlugin::new();
        plugin
            .invoke("open", vec![ExtValue::Str(":memory:".into())])
            .unwrap();
        plugin
            .invoke(
                "exec",
                vec![
                    ExtValue::Str(
                        "CREATE TABLE products (sku TEXT PRIMARY KEY, name TEXT, price REAL)".into(),
                    ),
                    ExtValue::List(vec![]),
                ],
            )
            .unwrap();

        plugin.invoke("tx_begin", vec![]).unwrap();
        let inserted = plugin
            .invoke(
                "exec",
                vec![
                    ExtValue::Str(
                        "INSERT INTO products (sku, name, price) VALUES (?1, ?2, ?3)".into(),
                    ),
                    ExtValue::List(vec![
                        ExtValue::Str("SKU-1".into()),
                        ExtValue::Str("Camera IP".into()),
                        ExtValue::F64(1499.5),
                    ]),
                ],
            )
            .unwrap();
        assert_eq!(inserted, ExtValue::I32(1));
        plugin.invoke("tx_commit", vec![]).unwrap();

        let one = plugin
            .invoke(
                "query_one",
                vec![
                    ExtValue::Str("SELECT sku, name, price FROM products WHERE sku = ?1".into()),
                    ExtValue::List(vec![ExtValue::Str("SKU-1".into())]),
                ],
            )
            .unwrap();
        let ExtValue::Map(row) = one else {
            panic!("expected row map");
        };
        assert_eq!(row.get("name"), Some(&ExtValue::Str("Camera IP".into())));
        assert_eq!(row.get("price"), Some(&ExtValue::F64(1499.5)));

        let missing = plugin.invoke(
            "query_one",
            vec![
                ExtValue::Str("SELECT sku FROM products WHERE sku = ?1".into()),
                ExtValue::List(vec![ExtValue::Str("NOPE".into())]),
            ],
        );
        assert!(missing.is_err());
    }
}
