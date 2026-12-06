//! Splitting a SQL script into statements without a full parser, used when
//! read-only mode is off (read-only mode executes the parser's own statements).

use crate::model::DbKind;

/// Split on top-level `;`, honouring quotes, comments and PostgreSQL `$tag$` bodies.
pub fn split_script(kind: DbKind, sql: &str) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\'' | '"' | '`' => {
                let q = c;
                cur.push(c);
                i += 1;
                while i < chars.len() {
                    cur.push(chars[i]);
                    if chars[i] == q {
                        if chars.get(i + 1) == Some(&q) {
                            cur.push(q);
                            i += 1;
                        } else {
                            break;
                        }
                    } else if chars[i] == '\\' && kind == DbKind::Mysql && q != '`' {
                        i += 1;
                        if let Some(n) = chars.get(i) {
                            cur.push(*n);
                        }
                    }
                    i += 1;
                }
            }
            '[' if kind == DbKind::Mssql => {
                while i < chars.len() {
                    cur.push(chars[i]);
                    if chars[i] == ']' {
                        break;
                    }
                    i += 1;
                }
            }
            '-' if chars.get(i + 1) == Some(&'-') => {
                while i < chars.len() && chars[i] != '\n' {
                    cur.push(chars[i]);
                    i += 1;
                }
                continue;
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                while i < chars.len() {
                    cur.push(chars[i]);
                    if chars[i] == '/' && i > 0 && chars[i - 1] == '*' && cur.len() > 3 {
                        break;
                    }
                    i += 1;
                }
            }
            '$' if kind == DbKind::Postgres => {
                // $tag$ ... $tag$
                let mut j = i + 1;
                while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                if chars.get(j) == Some(&'$') {
                    let tag: String = chars[i..=j].iter().collect();
                    let rest: String = chars[j + 1..].iter().collect();
                    if let Some(end) = rest.find(&tag) {
                        let body_len = rest[..end].chars().count();
                        let total = (j + 1 - i) + body_len + tag.chars().count();
                        cur.extend(&chars[i..i + total]);
                        i += total;
                        continue;
                    }
                }
                cur.push(c);
            }
            ';' => {
                push_stmt(&mut out, &mut cur);
            }
            _ => cur.push(c),
        }
        i += 1;
    }
    push_stmt(&mut out, &mut cur);
    out
}

fn push_stmt(out: &mut Vec<String>, cur: &mut String) {
    if has_code(cur) {
        out.push(cur.trim().to_string());
    }
    cur.clear();
}

/// True if the text contains anything besides whitespace and comments.
fn has_code(s: &str) -> bool {
    let mut rest = s.trim_start();
    loop {
        if let Some(r) = rest.strip_prefix("--") {
            rest = r.split_once('\n').map(|(_, t)| t).unwrap_or("").trim_start();
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/").map(|(_, t)| t).unwrap_or("").trim_start();
        } else {
            return !rest.is_empty();
        }
    }
}

/// Does this statement normally return a result set? Used as a hint (SQL Server
/// needs to know whether to stream rows or just count affected rows).
pub fn returns_rows(sql: &str) -> bool {
    let mut s = sql.trim_start();
    // skip leading comments
    loop {
        if let Some(r) = s.strip_prefix("--") {
            s = r.split_once('\n').map(|(_, t)| t).unwrap_or("").trim_start();
        } else if let Some(r) = s.strip_prefix("/*") {
            s = r.split_once("*/").map(|(_, t)| t).unwrap_or("").trim_start();
        } else {
            break;
        }
    }
    let word: String = s.chars().take_while(|c| c.is_alphabetic()).collect::<String>().to_ascii_lowercase();
    s.starts_with('(')
        || matches!(
            word.as_str(),
            "select"
                | "with"
                | "show"
                | "explain"
                | "describe"
                | "desc"
                | "pragma"
                | "values"
                | "table"
                | "exec"
                | "execute"
                | "call"
                | "returning"
        )
        || word.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_simple_and_ignores_empty() {
        assert_eq!(split_script(DbKind::Postgres, "SELECT 1; SELECT 2;; "), vec!["SELECT 1", "SELECT 2"]);
        assert!(split_script(DbKind::Postgres, "  -- only a comment\n").is_empty());
    }

    #[test]
    fn semicolons_in_strings_and_comments() {
        let v = split_script(DbKind::Postgres, "SELECT 'a;b'; -- x;y\nSELECT \"c;d\" /* ; */ ; SELECT 3");
        assert_eq!(v.len(), 3, "{v:?}");
        assert_eq!(v[0], "SELECT 'a;b'");
        let v = split_script(DbKind::Mysql, r"SELECT 'it\'s;fine'; SELECT 2");
        assert_eq!(v.len(), 2, "{v:?}");
        let v = split_script(DbKind::Mssql, "SELECT [a;b] FROM t; SELECT 2");
        assert_eq!(v.len(), 2, "{v:?}");
    }

    #[test]
    fn dollar_quoting() {
        let sql = "CREATE FUNCTION f() RETURNS int AS $body$ BEGIN RETURN 1; END; $body$ LANGUAGE plpgsql; SELECT f()";
        let v = split_script(DbKind::Postgres, sql);
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v[0].ends_with("plpgsql"));
    }

    #[test]
    fn row_hint() {
        assert!(returns_rows("  select 1"));
        assert!(returns_rows("-- hi\nWITH x AS (SELECT 1) SELECT * FROM x"));
        assert!(returns_rows("(SELECT 1)"));
        assert!(!returns_rows("INSERT INTO t VALUES (1)"));
        assert!(!returns_rows("update t set a=1"));
    }
}
