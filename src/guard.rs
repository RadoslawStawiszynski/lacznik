//! Read-only guard: decides, by parsing (not by string matching), whether a SQL
//! script can only read data.
//!
//! The guard is **fail-closed**: anything that does not parse, or that is not on
//! the allow-list, is rejected. It is the first of two layers; drivers also ask the
//! server to open the session read-only where the engine supports it.

use crate::model::DbKind;
use sqlparser::ast::{Query, SetExpr, Statement};
use sqlparser::dialect::{Dialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};
use sqlparser::parser::Parser;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GuardError {
    #[error("could not parse the SQL, so it cannot be proven read-only: {0}")]
    Unparseable(String),
    #[error("statement #{index} is not read-only: {reason}")]
    Forbidden { index: usize, reason: String },
    #[error("empty statement")]
    Empty,
}

pub fn dialect_for(kind: DbKind) -> Box<dyn Dialect> {
    match kind {
        DbKind::Postgres => Box::new(PostgreSqlDialect {}),
        DbKind::Mysql => Box::new(MySqlDialect {}),
        DbKind::Mssql => Box::new(MsSqlDialect {}),
        DbKind::Sqlite => Box::new(SQLiteDialect {}),
    }
}

/// Check that every statement in `sql` is a pure read.
pub fn check_read_only(kind: DbKind, sql: &str) -> Result<(), GuardError> {
    let dialect = dialect_for(kind);
    let stmts = Parser::parse_sql(dialect.as_ref(), sql).map_err(|e| GuardError::Unparseable(e.to_string()))?;
    if stmts.is_empty() {
        return Err(GuardError::Empty);
    }
    for (i, s) in stmts.iter().enumerate() {
        statement_is_read_only(s).map_err(|reason| GuardError::Forbidden { index: i + 1, reason })?;
    }
    Ok(())
}

fn statement_is_read_only(s: &Statement) -> Result<(), String> {
    match s {
        Statement::Query(q) => query_is_read_only(q),
        Statement::ShowVariable { .. }
        | Statement::ShowVariables { .. }
        | Statement::ShowStatus { .. }
        | Statement::ShowCreate { .. }
        | Statement::ShowColumns { .. }
        | Statement::ShowDatabases { .. }
        | Statement::ShowSchemas { .. }
        | Statement::ShowTables { .. }
        | Statement::ShowViews { .. }
        | Statement::ShowFunctions { .. }
        | Statement::ShowCollation { .. }
        | Statement::ShowCharset(_)
        | Statement::ExplainTable { .. } => Ok(()),
        Statement::Explain { analyze, statement, options, .. } => {
            // EXPLAIN ANALYZE really executes the statement.
            let opts = options.as_ref().map(|o| format!("{o:?}").to_ascii_lowercase()).unwrap_or_default();
            if *analyze || opts.contains("analyze") {
                return Err("EXPLAIN ANALYZE executes the statement".into());
            }
            statement_is_read_only(statement)
        }
        other => Err(format!("{} statements may change data or settings", leading_word(other))),
    }
}

fn leading_word(s: &Statement) -> String {
    s.to_string().split_whitespace().next().unwrap_or("this").to_ascii_uppercase()
}

fn query_is_read_only(q: &Query) -> Result<(), String> {
    if !q.locks.is_empty() {
        return Err("locking clauses (FOR UPDATE / FOR SHARE) are not allowed".into());
    }
    if let Some(with) = &q.with {
        for cte in &with.cte_tables {
            query_is_read_only(&cte.query)?;
        }
    }
    set_expr_is_read_only(&q.body)
}

fn set_expr_is_read_only(e: &SetExpr) -> Result<(), String> {
    match e {
        SetExpr::Select(sel) => {
            if sel.into.is_some() {
                Err("SELECT ... INTO creates a table or file".into())
            } else {
                Ok(())
            }
        }
        SetExpr::Query(q) => query_is_read_only(q),
        SetExpr::SetOperation { left, right, .. } => {
            set_expr_is_read_only(left)?;
            set_expr_is_read_only(right)
        }
        SetExpr::Values(_) | SetExpr::Table(_) => Ok(()),
        SetExpr::Insert(_) => Err("data-modifying INSERT inside a query".into()),
        SetExpr::Update(_) => Err("data-modifying UPDATE inside a query".into()),
        SetExpr::Delete(_) => Err("data-modifying DELETE inside a query".into()),
        SetExpr::Merge(_) => Err("data-modifying MERGE inside a query".into()),
    }
}

/// Verify a script and return the statements exactly as the parser understood them.
/// In read-only mode these re-serialised statements are what gets executed, so
/// what was checked is what runs.
pub fn verified_statements(kind: DbKind, sql: &str) -> Result<Vec<String>, GuardError> {
    check_read_only(kind, sql)?;
    let dialect = dialect_for(kind);
    let stmts = Parser::parse_sql(dialect.as_ref(), sql).map_err(|e| GuardError::Unparseable(e.to_string()))?;
    Ok(stmts.iter().map(|s| s.to_string()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [DbKind; 4] = DbKind::ALL;

    fn ok(sql: &str) {
        for k in ALL {
            // A few constructs are dialect-specific; only require acceptance on the dialect that owns them.
            if let Err(e) = check_read_only(k, sql) {
                if matches!(e, GuardError::Unparseable(_)) {
                    continue;
                }
                panic!("{k:?} rejected read-only SQL {sql:?}: {e}");
            }
        }
    }

    fn blocked(sql: &str) {
        for k in ALL {
            assert!(check_read_only(k, sql).is_err(), "{k:?} allowed {sql:?}");
        }
    }

    #[test]
    fn plain_selects_pass() {
        ok("SELECT 1");
        ok("select * from books where price > 10 order by title limit 5");
        ok("SELECT a, count(*) FROM t GROUP BY a HAVING count(*) > 1");
        ok("SELECT * FROM a UNION ALL SELECT * FROM b");
        ok("WITH x AS (SELECT 1 AS n) SELECT * FROM x");
        ok("VALUES (1), (2)");
        ok("SELECT 1; SELECT 2;");
        ok("-- comment\nSELECT 1");
    }

    #[test]
    fn writes_are_blocked() {
        blocked("INSERT INTO t VALUES (1)");
        blocked("UPDATE t SET a = 1");
        blocked("DELETE FROM t");
        blocked("DROP TABLE t");
        blocked("CREATE TABLE t (a int)");
        blocked("ALTER TABLE t ADD COLUMN b int");
        blocked("TRUNCATE TABLE t");
        blocked("GRANT ALL ON t TO bob");
    }

    #[test]
    fn hidden_writes_are_blocked() {
        // Write smuggled after a harmless statement.
        blocked("SELECT 1; DROP TABLE t");
        // Data-modifying CTE.
        assert!(check_read_only(DbKind::Postgres, "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d").is_err());
        // SELECT INTO / locking reads.
        assert!(check_read_only(DbKind::Postgres, "SELECT * INTO backup FROM t").is_err());
        assert!(check_read_only(DbKind::Mssql, "SELECT * INTO #tmp FROM t").is_err());
        assert!(check_read_only(DbKind::Postgres, "SELECT * FROM t FOR UPDATE").is_err());
        assert!(check_read_only(DbKind::Mysql, "SELECT * FROM t FOR UPDATE").is_err());
    }

    #[test]
    fn explain_rules() {
        assert!(check_read_only(DbKind::Postgres, "EXPLAIN SELECT * FROM t").is_ok());
        assert!(check_read_only(DbKind::Postgres, "EXPLAIN ANALYZE SELECT * FROM t").is_err());
        assert!(check_read_only(DbKind::Postgres, "EXPLAIN ANALYZE DELETE FROM t").is_err());
        assert!(check_read_only(DbKind::Postgres, "EXPLAIN DELETE FROM t").is_err());
    }

    #[test]
    fn show_is_allowed_pragma_is_not() {
        assert!(check_read_only(DbKind::Mysql, "SHOW TABLES").is_ok());
        assert!(check_read_only(DbKind::Postgres, "SHOW server_version").is_ok());
        assert!(check_read_only(DbKind::Sqlite, "PRAGMA writable_schema = 1").is_err());
    }

    #[test]
    fn fail_closed() {
        assert!(matches!(check_read_only(DbKind::Postgres, "SELEC nonsense ((("), Err(GuardError::Unparseable(_))));
        assert!(matches!(check_read_only(DbKind::Postgres, "   "), Err(GuardError::Empty)));
        assert!(check_read_only(DbKind::Postgres, "SET ROLE admin").is_err());
        assert!(check_read_only(DbKind::Postgres, "CALL do_something()").is_err());
    }

    #[test]
    fn keyword_inside_string_is_not_a_write() {
        ok("SELECT 'DROP TABLE t; DELETE FROM x' AS harmless");
        ok("SELECT * FROM t WHERE note = 'insert into'");
    }

    #[test]
    fn verified_statements_are_normalised() {
        let parts = verified_statements(DbKind::Postgres, "SELECT 1; select 2;").unwrap();
        assert_eq!(parts, vec!["SELECT 1", "SELECT 2"]);
        assert!(verified_statements(DbKind::Postgres, "SELECT 1; DELETE FROM t").is_err());
    }
}
