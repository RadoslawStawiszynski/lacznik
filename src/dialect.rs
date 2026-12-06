//! Per-engine SQL that Łącznik generates itself: identifier quoting, schema
//! introspection, and table preview paging. User SQL never passes through here.

use crate::model::{Cell, ColumnInfo, DbKind, IndexInfo, TableInfo};

/// Quote one identifier for the given engine.
pub fn quote_ident(kind: DbKind, name: &str) -> String {
    match kind {
        DbKind::Mysql => format!("`{}`", name.replace('`', "``")),
        DbKind::Mssql => format!("[{}]", name.replace(']', "]]")),
        DbKind::Postgres | DbKind::Sqlite => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// Schema-qualified, quoted table name. SQLite has a single implicit schema.
pub fn qualified(kind: DbKind, schema: &str, table: &str) -> String {
    if kind == DbKind::Sqlite || schema.is_empty() {
        quote_ident(kind, table)
    } else {
        format!("{}.{}", quote_ident(kind, schema), quote_ident(kind, table))
    }
}

pub fn preview_sql(kind: DbKind, schema: &str, table: &str, limit: usize, offset: usize) -> String {
    let t = qualified(kind, schema, table);
    match kind {
        DbKind::Mssql => format!("SELECT * FROM {t} ORDER BY (SELECT NULL) OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY"),
        _ => format!("SELECT * FROM {t} LIMIT {limit} OFFSET {offset}"),
    }
}

pub fn count_sql(kind: DbKind, schema: &str, table: &str) -> String {
    format!("SELECT COUNT(*) FROM {}", qualified(kind, schema, table))
}

pub fn databases_sql(kind: DbKind) -> Option<&'static str> {
    match kind {
        DbKind::Postgres => Some("SELECT datname FROM pg_database WHERE NOT datistemplate AND datallowconn ORDER BY 1"),
        DbKind::Mysql => Some("SELECT CAST(SCHEMA_NAME AS CHAR) FROM information_schema.SCHEMATA ORDER BY 1"),
        DbKind::Mssql => Some("SELECT name FROM sys.databases ORDER BY name"),
        DbKind::Sqlite => None,
    }
}

/// Columns query. Output columns, in order:
/// schema, table, kind (TABLE/VIEW), column, data type, nullable (YES/NO), default, is_pk (1/0).
pub fn columns_sql(kind: DbKind) -> &'static str {
    match kind {
        DbKind::Postgres => {
            "SELECT c.table_schema::text, c.table_name::text, \
                    CASE WHEN t.table_type = 'VIEW' THEN 'VIEW' ELSE 'TABLE' END, \
                    c.column_name::text, \
                    CASE WHEN c.data_type = 'USER-DEFINED' THEN c.udt_name ELSE c.data_type END::text, \
                    c.is_nullable::text, c.column_default::text, \
                    CASE WHEN EXISTS (SELECT 1 FROM information_schema.table_constraints tc \
                         JOIN information_schema.key_column_usage k \
                           ON k.constraint_name = tc.constraint_name AND k.constraint_schema = tc.constraint_schema \
                         WHERE tc.constraint_type = 'PRIMARY KEY' AND tc.table_schema = c.table_schema \
                           AND tc.table_name = c.table_name AND k.column_name = c.column_name) THEN 1 ELSE 0 END \
             FROM information_schema.columns c \
             JOIN information_schema.tables t ON t.table_schema = c.table_schema AND t.table_name = c.table_name \
             WHERE c.table_schema NOT IN ('pg_catalog', 'information_schema') AND c.table_schema NOT LIKE 'pg_toast%' \
             ORDER BY c.table_schema, c.table_name, c.ordinal_position"
        }
        DbKind::Mysql => {
            "SELECT CAST(c.TABLE_SCHEMA AS CHAR), CAST(c.TABLE_NAME AS CHAR), \
                    IF(t.TABLE_TYPE = 'VIEW', 'VIEW', 'TABLE'), CAST(c.COLUMN_NAME AS CHAR), \
                    CAST(c.COLUMN_TYPE AS CHAR), CAST(c.IS_NULLABLE AS CHAR), CAST(c.COLUMN_DEFAULT AS CHAR), \
                    IF(c.COLUMN_KEY = 'PRI', 1, 0) \
             FROM information_schema.COLUMNS c \
             JOIN information_schema.TABLES t ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME \
             WHERE c.TABLE_SCHEMA NOT IN ('mysql', 'information_schema', 'performance_schema', 'sys') \
             ORDER BY c.TABLE_SCHEMA, c.TABLE_NAME, c.ORDINAL_POSITION"
        }
        DbKind::Mssql => {
            "SELECT c.TABLE_SCHEMA, c.TABLE_NAME, CASE WHEN t.TABLE_TYPE = 'VIEW' THEN 'VIEW' ELSE 'TABLE' END, \
                    c.COLUMN_NAME, \
                    c.DATA_TYPE + CASE WHEN c.CHARACTER_MAXIMUM_LENGTH IS NULL THEN '' \
                         WHEN c.CHARACTER_MAXIMUM_LENGTH = -1 THEN '(max)' \
                         ELSE '(' + CAST(c.CHARACTER_MAXIMUM_LENGTH AS varchar(10)) + ')' END, \
                    c.IS_NULLABLE, c.COLUMN_DEFAULT, \
                    CASE WHEN EXISTS (SELECT 1 FROM INFORMATION_SCHEMA.TABLE_CONSTRAINTS tc \
                         JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE k \
                           ON k.CONSTRAINT_NAME = tc.CONSTRAINT_NAME AND k.TABLE_SCHEMA = tc.TABLE_SCHEMA \
                         WHERE tc.CONSTRAINT_TYPE = 'PRIMARY KEY' AND tc.TABLE_SCHEMA = c.TABLE_SCHEMA \
                           AND tc.TABLE_NAME = c.TABLE_NAME AND k.COLUMN_NAME = c.COLUMN_NAME) THEN 1 ELSE 0 END \
             FROM INFORMATION_SCHEMA.COLUMNS c \
             JOIN INFORMATION_SCHEMA.TABLES t ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME \
             ORDER BY c.TABLE_SCHEMA, c.TABLE_NAME, c.ORDINAL_POSITION"
        }
        DbKind::Sqlite => {
            "SELECT 'main', m.name, CASE m.type WHEN 'view' THEN 'VIEW' ELSE 'TABLE' END, p.name, p.type, \
                    CASE WHEN p.\"notnull\" = 0 THEN 'YES' ELSE 'NO' END, p.dflt_value, CASE WHEN p.pk > 0 THEN 1 ELSE 0 END \
             FROM sqlite_master m JOIN pragma_table_info(m.name) p \
             WHERE m.type IN ('table', 'view') AND m.name NOT LIKE 'sqlite_%' \
             ORDER BY m.name, p.cid"
        }
    }
}

/// Indexes query. Output columns: schema, table, index name, columns, is_unique (1/0), is_primary (1/0).
pub fn indexes_sql(kind: DbKind) -> &'static str {
    match kind {
        DbKind::Postgres => {
            "SELECT n.nspname::text, t.relname::text, i.relname::text, \
                    (SELECT string_agg(a.attname::text, ', ' ORDER BY k.ord) \
                       FROM unnest(ix.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord) \
                       JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = k.attnum), \
                    CASE WHEN ix.indisunique THEN 1 ELSE 0 END, CASE WHEN ix.indisprimary THEN 1 ELSE 0 END \
             FROM pg_index ix \
             JOIN pg_class t ON t.oid = ix.indrelid JOIN pg_class i ON i.oid = ix.indexrelid \
             JOIN pg_namespace n ON n.oid = t.relnamespace \
             WHERE n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg_toast%' \
             ORDER BY 1, 2, 3"
        }
        DbKind::Mysql => {
            "SELECT CAST(TABLE_SCHEMA AS CHAR), CAST(TABLE_NAME AS CHAR), CAST(INDEX_NAME AS CHAR), \
                    CAST(GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX SEPARATOR ', ') AS CHAR), \
                    IF(MIN(NON_UNIQUE) = 0, 1, 0), IF(INDEX_NAME = 'PRIMARY', 1, 0) \
             FROM information_schema.STATISTICS \
             WHERE TABLE_SCHEMA NOT IN ('mysql', 'information_schema', 'performance_schema', 'sys') \
             GROUP BY TABLE_SCHEMA, TABLE_NAME, INDEX_NAME ORDER BY 1, 2, 3"
        }
        DbKind::Mssql => {
            "SELECT s.name, t.name, i.name, \
                    STUFF((SELECT ', ' + c.name FROM sys.index_columns ic \
                           JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
                           WHERE ic.object_id = i.object_id AND ic.index_id = i.index_id AND ic.is_included_column = 0 \
                           ORDER BY ic.key_ordinal FOR XML PATH('')), 1, 2, ''), \
                    CAST(i.is_unique AS int), CAST(i.is_primary_key AS int) \
             FROM sys.indexes i JOIN sys.tables t ON t.object_id = i.object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id WHERE i.name IS NOT NULL ORDER BY 1, 2, 3"
        }
        DbKind::Sqlite => {
            "SELECT 'main', m.name, il.name, (SELECT group_concat(name, ', ') FROM pragma_index_info(il.name)), \
                    il.\"unique\", CASE WHEN il.origin = 'pk' THEN 1 ELSE 0 END \
             FROM sqlite_master m JOIN pragma_index_list(m.name) il WHERE m.type = 'table' ORDER BY 2, 3"
        }
    }
}

fn text(c: &Cell) -> String {
    match c {
        Cell::Null => String::new(),
        other => other.display().into_owned(),
    }
}

fn flag(c: &Cell) -> bool {
    matches!(text(c).as_str(), "1" | "t" | "true")
}

/// Assemble the tree from the two introspection result sets.
pub fn build_tables(columns: &[Vec<Cell>], indexes: &[Vec<Cell>]) -> Vec<TableInfo> {
    let mut tables: Vec<TableInfo> = Vec::new();
    for r in columns.iter().filter(|r| r.len() >= 8) {
        let (schema, name) = (text(&r[0]), text(&r[1]));
        let idx = match tables.iter().rposition(|t| t.schema == schema && t.name == name) {
            Some(i) => i,
            None => {
                tables.push(TableInfo { schema, name, is_view: text(&r[2]) == "VIEW", columns: vec![], indexes: vec![] });
                tables.len() - 1
            }
        };
        tables[idx].columns.push(ColumnInfo {
            name: text(&r[3]),
            data_type: text(&r[4]),
            nullable: text(&r[5]).eq_ignore_ascii_case("YES"),
            default: if r[6].is_null() { None } else { Some(text(&r[6])) },
            primary_key: flag(&r[7]),
        });
    }
    for r in indexes.iter().filter(|r| r.len() >= 6) {
        let (schema, name) = (text(&r[0]), text(&r[1]));
        if let Some(t) = tables.iter_mut().find(|t| t.schema == schema && t.name == name) {
            t.indexes.push(IndexInfo { name: text(&r[2]), columns: text(&r[3]), unique: flag(&r[4]), primary: flag(&r[5]) });
        }
    }
    tables
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_escapes_the_quote_char() {
        assert_eq!(quote_ident(DbKind::Postgres, "we\"ird"), "\"we\"\"ird\"");
        assert_eq!(quote_ident(DbKind::Mysql, "we`ird"), "`we``ird`");
        assert_eq!(quote_ident(DbKind::Mssql, "we]ird"), "[we]]ird]");
    }

    #[test]
    fn paging_sql_per_engine() {
        assert_eq!(preview_sql(DbKind::Postgres, "public", "books", 100, 200), "SELECT * FROM \"public\".\"books\" LIMIT 100 OFFSET 200");
        assert_eq!(preview_sql(DbKind::Sqlite, "main", "books", 10, 0), "SELECT * FROM \"books\" LIMIT 10 OFFSET 0");
        assert!(preview_sql(DbKind::Mssql, "dbo", "books", 10, 20).ends_with("OFFSET 20 ROWS FETCH NEXT 10 ROWS ONLY"));
        assert_eq!(preview_sql(DbKind::Mysql, "shop", "books", 5, 5), "SELECT * FROM `shop`.`books` LIMIT 5 OFFSET 5");
    }

    #[test]
    fn tree_building() {
        let t = |s: &str| Cell::Text(s.to_string());
        let cols = vec![
            vec![t("public"), t("books"), t("TABLE"), t("id"), t("integer"), t("NO"), Cell::Null, Cell::Num("1".into())],
            vec![t("public"), t("books"), t("TABLE"), t("title"), t("text"), t("YES"), t("'x'"), Cell::Num("0".into())],
            vec![t("public"), t("v"), t("VIEW"), t("a"), t("text"), t("YES"), Cell::Null, Cell::Num("0".into())],
        ];
        let idx = vec![vec![t("public"), t("books"), t("books_pkey"), t("id"), Cell::Num("1".into()), Cell::Num("1".into())]];
        let tables = build_tables(&cols, &idx);
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0].columns.len(), 2);
        assert!(tables[0].columns[0].primary_key && !tables[0].columns[0].nullable);
        assert!(tables[0].indexes[0].primary && tables[0].indexes[0].unique);
        assert!(tables[1].is_view);
    }
}
