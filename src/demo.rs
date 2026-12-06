//! Demo data: a fictional bookshop ("Księgarnia Pod Kotem"), available for all four
//! engines. Used by the integration tests, the screenshots and `lacznik demo`.
//! All names and figures are invented.

use crate::model::DbKind;

const AUTHORS: &[(&str, &str, i32)] = &[
    ("Halina Wrzos", "PL", 1951),
    ("Tomasz Kierunek", "PL", 1978),
    ("Ingrid Aalto", "FI", 1964),
    ("Marcus Delacroix", "FR", 1939),
    ("Yuki Hanamura", "JP", 1985),
    ("Oluwaseun Adeyemi", "NG", 1972),
];

/// (author_id, title, price, published, in_stock)
const BOOKS: &[(i32, &str, &str, &str, bool)] = &[
    (1, "Zimowy ogród", "39.90", "1994-03-12", true),
    (1, "Lampa na brzegu", "44.50", "2001-09-01", true),
    (2, "Mapa bez północy", "52.00", "2015-05-20", true),
    (2, "Zażółć gęślą jaźń", "29.99", "2019-11-02", false),
    (3, "The Lighthouse Ledger", "34.00", "1999-06-15", true),
    (3, "Snow Over Kemi", "31.50", "2008-01-30", true),
    (3, "Quiet Engines", "47.25", "2016-10-10", false),
    (4, "Les Heures grises", "27.80", "1976-04-04", true),
    (4, "Carnet d'un cartographe", "41.00", "1983-12-12", true),
    (5, "Paper Lanterns", "36.40", "2012-07-07", true),
    (5, "The Tide Clerk", "38.90", "2018-02-14", true),
    (5, "Midnight Ferry", "33.00", "2021-08-19", false),
    (6, "Harmattan Notes", "45.00", "2005-03-03", true),
    (6, "A Map of Small Mercies", "49.90", "2013-09-09", true),
    (6, "Salt and Iron", "42.70", "2022-05-05", true),
];

const CUSTOMERS: &[(&str, &str)] = &[
    ("Anna Przykładowska", "anna@example.test"),
    ("Jan Testowy", "jan@example.test"),
    ("Mei Lin", "mei@example.test"),
    ("Sofia Ricci", "sofia@example.test"),
];

/// (customer_id, ordered_at, total)
const ORDERS: &[(i32, &str, &str)] = &[
    (1, "2026-01-03 10:15:00", "84.40"),
    (2, "2026-01-05 18:02:00", "29.99"),
    (1, "2026-02-11 09:30:00", "52.00"),
    (3, "2026-02-14 20:45:00", "71.50"),
    (4, "2026-03-01 12:00:00", "124.15"),
    (2, "2026-03-09 16:20:00", "36.40"),
];

fn lit(kind: DbKind, s: &str) -> String {
    let q = s.replace('\'', "''");
    if kind == DbKind::Mssql { format!("N'{q}'") } else { format!("'{q}'") }
}

/// Statements that (re)create the bookshop schema and fill it.
pub fn seed_sql(kind: DbKind) -> Vec<String> {
    let (id, text, money, ts, boolean) = match kind {
        DbKind::Postgres => ("SERIAL PRIMARY KEY", "TEXT", "NUMERIC(8,2)", "TIMESTAMP", "BOOLEAN"),
        DbKind::Mysql => ("INT AUTO_INCREMENT PRIMARY KEY", "VARCHAR(200)", "DECIMAL(8,2)", "DATETIME", "BOOLEAN"),
        DbKind::Mssql => ("INT IDENTITY(1,1) PRIMARY KEY", "NVARCHAR(200)", "DECIMAL(8,2)", "DATETIME2", "BIT"),
        DbKind::Sqlite => ("INTEGER PRIMARY KEY AUTOINCREMENT", "TEXT", "NUMERIC", "TEXT", "BOOLEAN"),
    };
    let b = |v: bool| match (kind, v) {
        (DbKind::Postgres | DbKind::Mysql, true) => "TRUE",
        (DbKind::Postgres | DbKind::Mysql, false) => "FALSE",
        (_, true) => "1",
        (_, false) => "0",
    };

    let mut v: Vec<String> = vec![
        "DROP VIEW IF EXISTS v_bestsellers".into(),
        "DROP TABLE IF EXISTS orders".into(),
        "DROP TABLE IF EXISTS customers".into(),
        "DROP TABLE IF EXISTS books".into(),
        "DROP TABLE IF EXISTS authors".into(),
        format!("CREATE TABLE authors (id {id}, name {text} NOT NULL, country CHAR(2) NOT NULL, born INT)"),
        format!(
            "CREATE TABLE books (id {id}, author_id INT NOT NULL REFERENCES authors(id), title {text} NOT NULL, \
             price {money} NOT NULL, published DATE, in_stock {boolean} NOT NULL DEFAULT {})",
            b(true)
        ),
        "CREATE INDEX idx_books_title ON books (title)".into(),
        "CREATE UNIQUE INDEX idx_books_author_title ON books (author_id, title)".into(),
        format!("CREATE TABLE customers (id {id}, name {text} NOT NULL, email {text} NOT NULL)"),
        format!(
            "CREATE TABLE orders (id {id}, customer_id INT NOT NULL REFERENCES customers(id), ordered_at {ts} NOT NULL, total {money} NOT NULL)"
        ),
    ];
    for (name, country, born) in AUTHORS {
        v.push(format!("INSERT INTO authors (name, country, born) VALUES ({}, '{country}', {born})", lit(kind, name)));
    }
    for (a, title, price, published, stock) in BOOKS {
        v.push(format!(
            "INSERT INTO books (author_id, title, price, published, in_stock) VALUES ({a}, {}, {price}, '{published}', {})",
            lit(kind, title),
            b(*stock)
        ));
    }
    for (name, email) in CUSTOMERS {
        v.push(format!("INSERT INTO customers (name, email) VALUES ({}, {})", lit(kind, name), lit(kind, email)));
    }
    for (c, at, total) in ORDERS {
        v.push(format!("INSERT INTO orders (customer_id, ordered_at, total) VALUES ({c}, '{at}', {total})"));
    }
    v.push(
        "CREATE VIEW v_bestsellers AS SELECT b.title, a.name AS author, b.price \
         FROM books b JOIN authors a ON a.id = b.author_id WHERE b.price > 40"
            .into(),
    );
    v
}

pub const BOOK_COUNT: usize = BOOKS.len();
pub const AUTHOR_COUNT: usize = AUTHORS.len();

/// A query producing exactly 100 000 rows, per engine (used by tests and demos).
pub fn hundred_thousand_rows_sql(kind: DbKind) -> &'static str {
    match kind {
        DbKind::Postgres => "SELECT g AS n, 'row ' || g AS label, g * 1.5 AS value FROM generate_series(1, 100000) g",
        // MariaDB sequence engine.
        DbKind::Mysql => "SELECT seq AS n, CONCAT('row ', seq) AS label, seq * 1.5 AS value FROM seq_1_to_100000",
        DbKind::Mssql => {
            "SELECT TOP 100000 ROW_NUMBER() OVER (ORDER BY (SELECT NULL)) AS n, 'row' AS label, 1.5 AS value \
             FROM sys.all_objects a CROSS JOIN sys.all_objects b"
        }
        DbKind::Sqlite => {
            "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < 100000) \
             SELECT n, 'row ' || n AS label, n * 1.5 AS value FROM c"
        }
    }
}

/// A statement that runs for about `secs` seconds without returning rows quickly.
pub fn sleep_sql(kind: DbKind, secs: u32) -> String {
    match kind {
        DbKind::Postgres => format!("SELECT pg_sleep({secs})"),
        DbKind::Mysql => format!("SELECT SLEEP({secs})"),
        DbKind::Mssql => format!("WAITFOR DELAY '00:00:{secs:02}'"),
        DbKind::Sqlite => {
            "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < 500000000) SELECT count(*) FROM c".into()
        }
    }
}

/// Create (or overwrite) a SQLite demo database with the bookshop data.
pub async fn create_sqlite(path: &std::path::Path) -> Result<(), crate::error::DbError> {
    use crate::model::Profile;
    use crate::session::Session;
    if path.exists() {
        std::fs::remove_file(path).map_err(|e| crate::error::DbError::other(e.to_string()))?;
    }
    std::fs::File::create(path).map_err(|e| crate::error::DbError::other(e.to_string()))?;
    let mut p = Profile::new("demo", DbKind::Sqlite);
    p.database = path.display().to_string();
    p.read_only = false;
    let s = Session::new(p, None);
    let token = tokio_util::sync::CancellationToken::new();
    for stmt in seed_sql(DbKind::Sqlite) {
        s.execute(&stmt, &token).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_engine_has_a_complete_seed() {
        for k in DbKind::ALL {
            let sql = seed_sql(k);
            assert!(sql.len() > 30, "{k:?}");
            assert!(sql.iter().any(|s| s.starts_with("CREATE VIEW")));
            assert_eq!(sql.iter().filter(|s| s.starts_with("INSERT INTO books")).count(), BOOK_COUNT);
        }
    }

    #[test]
    fn mssql_uses_unicode_literals() {
        let sql = seed_sql(DbKind::Mssql).join("\n");
        assert!(sql.contains("N'Zażółć gęślą jaźń'"));
        assert!(!seed_sql(DbKind::Postgres).join("\n").contains("N'"));
    }

    #[test]
    fn apostrophes_are_escaped() {
        assert!(seed_sql(DbKind::Postgres).join("\n").contains("'Carnet d''un cartographe'"));
    }
}
