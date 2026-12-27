//! The columns this crate writes, per table, and a check that the live
//! database has them.
//!
//! Why this matters: QWP rejects a whole batch if any row in it doesn't
//! match the table, and the sender then stops accepting data. Checking the
//! schema before trading starts turns that mid-day failure into a loud
//! startup error. A unit test keeps this list in sync with
//! `deploy/questdb/schema.sql`.

use crate::query::QueryClient;
use crate::{Result, StoreError};

/// `(table, [(column, QuestDB type as reported by table_columns())])`.
pub const TABLES: &[(&str, &[(&str, &str)])] = &[
    ("bars_1m", BAR_COLUMNS),
    ("bars_daily", BAR_COLUMNS),
    (
        "exchange_financial_fact",
        &[
            ("ts", "TIMESTAMP"),
            ("exchange", "SYMBOL"),
            ("filing_id", "VARCHAR"),
            ("isin", "SYMBOL"),
            ("symbol", "SYMBOL"),
            ("scope", "SYMBOL"),
            ("period_start", "TIMESTAMP"),
            ("period_end", "TIMESTAMP"),
            ("metric", "SYMBOL"),
            ("unit", "SYMBOL"),
            ("amount", "DOUBLE"),
        ],
    ),
    (
        "nse_delivery",
        &[
            ("ts", "TIMESTAMP"),
            ("symbol", "SYMBOL"),
            ("series", "SYMBOL"),
            ("traded_qty", "LONG"),
            ("delivered_qty", "LONG"),
            ("delivery_pct", "DOUBLE"),
        ],
    ),
    (
        "nse_index_close",
        &[
            ("ts", "TIMESTAMP"),
            ("index_name", "SYMBOL"),
            ("close", "DOUBLE"),
        ],
    ),
    (
        "nse_industry_snapshot",
        &[
            ("ts", "TIMESTAMP"),
            ("isin", "SYMBOL"),
            ("symbol", "SYMBOL"),
            ("industry", "SYMBOL"),
            ("series", "SYMBOL"),
        ],
    ),
    (
        "nse_action_notice",
        &[
            ("ts", "TIMESTAMP"),
            ("symbol", "SYMBOL"),
            ("series", "SYMBOL"),
            ("source_line", "INT"),
            ("purpose", "VARCHAR"),
            ("ex_date", "TIMESTAMP"),
            ("record_date", "TIMESTAMP"),
        ],
    ),
];

const BAR_COLUMNS: &[(&str, &str)] = &[
    ("ts", "TIMESTAMP"),
    ("segment", "SYMBOL"),
    ("security_id", "INT"),
    ("symbol", "SYMBOL"),
    ("open", "DOUBLE"),
    ("high", "DOUBLE"),
    ("low", "DOUBLE"),
    ("close", "DOUBLE"),
    ("volume", "LONG"),
    ("oi", "LONG"),
    ("source", "SYMBOL"),
];

/// Compares [`TABLES`] with the live database and reports every problem at
/// once. Extra columns in the database are fine; missing or differently
/// typed ones are not.
pub fn verify(q: &mut QueryClient) -> Result<()> {
    let mut problems = Vec::new();
    for (table, columns) in TABLES {
        let actual = match q.string_pairs(&format!(
            "SELECT \"column\", type FROM table_columns('{table}')"
        )) {
            Ok(rows) => rows,
            Err(e) => {
                problems.push(format!("{table}: cannot read columns ({e})"));
                continue;
            }
        };
        if actual.is_empty() {
            problems.push(format!("{table}: table missing"));
            continue;
        }
        for (col, ty) in *columns {
            match actual.iter().find(|(c, _)| c == col) {
                None => problems.push(format!("{table}.{col}: column missing")),
                Some((_, actual_ty)) if !actual_ty.eq_ignore_ascii_case(ty) => {
                    problems.push(format!("{table}.{col}: type is {actual_ty}, expected {ty}"));
                }
                Some(_) => {}
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(StoreError::Config(format!(
            "database schema does not match (run scripts/questdb.sh init?): {}",
            problems.join("; ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA_SQL: &str = include_str!("../../../deploy/questdb/schema.sql");

    /// Pulls `(column, TYPE)` pairs out of each CREATE TABLE in schema.sql.
    fn parse_schema_sql() -> Vec<(String, Vec<(String, String)>)> {
        let mut out = Vec::new();
        let mut current: Option<(String, Vec<(String, String)>)> = None;
        for raw in SCHEMA_SQL.lines() {
            let line = raw.split("--").next().unwrap_or("").trim();
            if let Some(rest) = line.strip_prefix("ALTER TABLE ") {
                // `ALTER TABLE t ADD COLUMN IF NOT EXISTS c TYPE;`
                let words: Vec<&str> = rest.trim_end_matches(';').split_whitespace().collect();
                if let [table, "ADD", "COLUMN", "IF", "NOT", "EXISTS", col, ty] = words[..] {
                    let t = out
                        .iter_mut()
                        .find(|(name, _): &&mut (String, Vec<(String, String)>)| name == table)
                        .unwrap_or_else(|| panic!("ALTER of unknown table {table}"));
                    t.1.push((col.to_owned(), ty.to_owned()));
                } else {
                    panic!("unsupported ALTER in schema.sql: {line}");
                }
            } else if let Some(rest) = line.strip_prefix("CREATE TABLE IF NOT EXISTS ") {
                let name = rest.trim_end_matches('(').trim().to_owned();
                current = Some((name, Vec::new()));
            } else if line.starts_with(')') {
                if let Some(t) = current.take() {
                    out.push(t);
                }
            } else if let Some((_, cols)) = current.as_mut()
                && !line.is_empty()
            {
                let def = line.trim_end_matches(',');
                let mut parts = def.splitn(2, ' ');
                let col = parts.next().unwrap_or("").to_owned();
                let rest = parts.next().unwrap_or("");
                // Type is the first word, plus "(p, s)" for DECIMAL.
                let ty = if rest.starts_with("DECIMAL") {
                    rest.split(')').next().unwrap_or("").replace(' ', "") + ")"
                } else {
                    rest.split_whitespace().next().unwrap_or("").to_owned()
                };
                cols.push((col, ty));
            }
        }
        out
    }

    #[test]
    fn code_matches_schema_sql() {
        let sql = parse_schema_sql();
        assert_eq!(
            sql.len(),
            TABLES.len(),
            "table count differs from schema.sql"
        );
        for (table, columns) in TABLES {
            let (_, sql_cols) = sql
                .iter()
                .find(|(t, _)| t == table)
                .unwrap_or_else(|| panic!("{table} not in schema.sql"));
            let ours: Vec<(String, String)> = columns
                .iter()
                .map(|(c, t)| ((*c).to_owned(), (*t).to_owned()))
                .collect();
            assert_eq!(&ours, sql_cols, "columns of {table} differ from schema.sql");
        }
    }
}
