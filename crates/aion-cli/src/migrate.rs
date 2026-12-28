use std::collections::BTreeMap;

use aion_ast::{AionType, ExprKind, FieldDef, ModelNode, NodeKind, Program};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SqlDialect {
    Sqlite,
    Postgres,
}

impl SqlDialect {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sqlite" | "sqlite3" => Ok(Self::Sqlite),
            "postgres" | "postgresql" | "pg" => Ok(Self::Postgres),
            other => Err(format!(
                "unsupported SQL dialect `{other}` (expected sqlite or postgres)"
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MigrationPlan {
    pub ok: bool,
    pub dialect: SqlDialect,
    pub tables_created: Vec<String>,
    pub columns_added: Vec<String>,
    pub sql: String,
}

fn to_snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    out
}

fn sql_type_for(ty: &AionType, dialect: SqlDialect) -> (&'static str, bool) {
    match ty {
        AionType::Opt(inner) => {
            let (base, _) = sql_type_for(inner, dialect);
            (base, true)
        }
        AionType::Str | AionType::EnumRef(_) => ("TEXT", false),
        AionType::I32 | AionType::U32 => match dialect {
            SqlDialect::Sqlite => ("INTEGER", false),
            SqlDialect::Postgres => ("INTEGER", false),
        },
        AionType::I64 | AionType::U64 | AionType::Ts => match dialect {
            SqlDialect::Sqlite => ("INTEGER", false),
            SqlDialect::Postgres => ("BIGINT", false),
        },
        AionType::F64 => match dialect {
            SqlDialect::Sqlite => ("REAL", false),
            SqlDialect::Postgres => ("DOUBLE PRECISION", false),
        },
        AionType::Bool => match dialect {
            SqlDialect::Sqlite => ("INTEGER", false),
            SqlDialect::Postgres => ("BOOLEAN", false),
        },
        AionType::Bytes => match dialect {
            SqlDialect::Sqlite => ("BLOB", false),
            SqlDialect::Postgres => ("BYTEA", false),
        },
        AionType::List(_) | AionType::Map(_, _) | AionType::ModelRef(_) | AionType::ExtType { .. } | AionType::Any => {
            match dialect {
                SqlDialect::Sqlite => ("TEXT", false),
                SqlDialect::Postgres => ("JSONB", false),
            }
        }
        AionType::Void | AionType::Named(_) | AionType::Unknown => ("TEXT", true),
    }
}

fn format_column_def(field: &FieldDef, dialect: SqlDialect) -> String {
    let (sql_ty, is_nullable) = sql_type_for(&field.ty, dialect);
    let mut parts = vec![format!("\"{}\"", field.name), sql_ty.to_string()];
    if field.name == "id" {
        parts.push("PRIMARY KEY".to_string());
    } else if !is_nullable {
        parts.push("NOT NULL".to_string());
    }

    let mut checks = Vec::new();
    for c in &field.constraints {
        match c.key.as_str() {
            "default" => match &c.value.kind {
                ExprKind::Int(n) => parts.push(format!("DEFAULT {n}")),
                ExprKind::Float(f) => parts.push(format!("DEFAULT {f}")),
                ExprKind::Bool(b) => match dialect {
                    SqlDialect::Sqlite => parts.push(format!("DEFAULT {}", if *b { 1 } else { 0 })),
                    SqlDialect::Postgres => parts.push(format!("DEFAULT {b}")),
                },
                ExprKind::Str(s) => {
                    parts.push(format!("DEFAULT '{}'", s.replace('\'', "''")));
                }
                ExprKind::Null => parts.push("DEFAULT NULL".to_string()),
                _ => {}
            },
            "min" => match &c.value.kind {
                ExprKind::Int(n) => checks.push(format!("\"{}\" >= {n}", field.name)),
                ExprKind::Float(f) => checks.push(format!("\"{}\" >= {f}", field.name)),
                _ => {}
            },
            "max" => match &c.value.kind {
                ExprKind::Int(n) => checks.push(format!("\"{}\" <= {n}", field.name)),
                ExprKind::Float(f) => checks.push(format!("\"{}\" <= {f}", field.name)),
                _ => {}
            },
            _ => {}
        }
    }
    if !checks.is_empty() {
        parts.push(format!("CHECK ({})", checks.join(" AND ")));
    }
    parts.join(" ")
}

fn collect_models(program: &Program) -> BTreeMap<String, &ModelNode> {
    let mut map = BTreeMap::new();
    for node in &program.nodes {
        if let NodeKind::Model(m) = &node.kind {
            map.insert(to_snake_case(&m.name), m);
        }
    }
    map
}

/// Deterministically generates SQL DDL migration statements from `#M_*` models.
/// When `prev_program` is supplied, emits `CREATE TABLE IF NOT EXISTS` for new tables and
/// additive `ALTER TABLE ... ADD COLUMN` statements for newly introduced fields.
pub fn generate_sql_migration(
    program: &Program,
    dialect: SqlDialect,
    prev_program: Option<&Program>,
) -> MigrationPlan {
    let cur_models = collect_models(program);
    let prev_models = prev_program.map(collect_models).unwrap_or_default();
    let mut tables_created = Vec::new();
    let mut columns_added = Vec::new();
    let mut statements = Vec::new();

    statements.push(format!(
        "-- Generated deterministically by `aion migrate` (dialect: {:?})",
        dialect
    ));

    for (table, model) in cur_models {
        if let Some(prev) = prev_models.get(&table) {
            for field in &model.fields {
                if !prev.fields.iter().any(|pf| pf.name == field.name) {
                    let col_def = format_column_def(field, dialect);
                    statements.push(format!("ALTER TABLE \"{table}\" ADD COLUMN {col_def};"));
                    columns_added.push(format!("{table}.{}", field.name));
                }
            }
        } else {
            let cols: Vec<String> = model
                .fields
                .iter()
                .map(|f| format!("  {}", format_column_def(f, dialect)))
                .collect();
            statements.push(format!(
                "CREATE TABLE IF NOT EXISTS \"{table}\" (\n{}\n);",
                cols.join(",\n")
            ));
            tables_created.push(table);
        }
    }

    MigrationPlan {
        ok: true,
        dialect,
        tables_created,
        columns_added,
        sql: statements.join("\n\n") + "\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_initial_and_additive_sql_migrations_from_models() {
        let v1 = aion_parser::parse_program(
            r#"
#M_Quote:Quote{id:str, total:f64[min:0, default:0.0], notes:opt<str>}
"#,
        )
        .unwrap();
        let plan_pg = generate_sql_migration(&v1, SqlDialect::Postgres, None);
        assert_eq!(plan_pg.tables_created, vec!["quote"]);
        assert!(plan_pg.sql.contains("CREATE TABLE IF NOT EXISTS \"quote\""));
        assert!(plan_pg.sql.contains("\"id\" TEXT PRIMARY KEY"));
        assert!(plan_pg.sql.contains("DOUBLE PRECISION NOT NULL DEFAULT 0 CHECK (\"total\" >= 0)"));
        assert!(plan_pg.sql.contains("\"notes\" TEXT"));

        let v2 = aion_parser::parse_program(
            r#"
#M_Quote:Quote{id:str, total:f64[min:0, default:0.0], notes:opt<str>, currency:str[default:"MXN"], items:list<str>}
#M_Customer:Customer{id:str, name:str}
"#,
        )
        .unwrap();
        let diff_pg = generate_sql_migration(&v2, SqlDialect::Postgres, Some(&v1));
        assert_eq!(diff_pg.tables_created, vec!["customer"]);
        assert_eq!(diff_pg.columns_added, vec!["quote.currency", "quote.items"]);
        assert!(diff_pg.sql.contains("ALTER TABLE \"quote\" ADD COLUMN \"currency\" TEXT NOT NULL DEFAULT 'MXN';"));
        assert!(diff_pg.sql.contains("ALTER TABLE \"quote\" ADD COLUMN \"items\" JSONB NOT NULL;"));
    }
}
