//! A small SQL tokenizer for syntax highlighting. Pure and testable: the egui layer
//! only maps token kinds to colours.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tok {
    Keyword,
    Function,
    String,
    QuotedIdent,
    Number,
    Comment,
    Punct,
    Plain,
}

const KEYWORDS: &[&str] = &[
    "select",
    "from",
    "where",
    "and",
    "or",
    "not",
    "in",
    "is",
    "null",
    "like",
    "ilike",
    "between",
    "exists",
    "as",
    "on",
    "join",
    "inner",
    "left",
    "right",
    "full",
    "outer",
    "cross",
    "group",
    "by",
    "order",
    "having",
    "limit",
    "offset",
    "fetch",
    "next",
    "rows",
    "row",
    "only",
    "union",
    "all",
    "distinct",
    "insert",
    "into",
    "values",
    "update",
    "set",
    "delete",
    "create",
    "table",
    "view",
    "index",
    "unique",
    "drop",
    "alter",
    "add",
    "column",
    "primary",
    "key",
    "foreign",
    "references",
    "default",
    "constraint",
    "with",
    "recursive",
    "case",
    "when",
    "then",
    "else",
    "end",
    "asc",
    "desc",
    "top",
    "explain",
    "analyze",
    "show",
    "describe",
    "pragma",
    "begin",
    "commit",
    "rollback",
    "truncate",
    "returning",
    "using",
    "over",
    "partition",
    "true",
    "false",
    "if",
    "cast",
    "intersect",
    "except",
    "waitfor",
    "delay",
    "exec",
    "execute",
    "use",
    "database",
    "schema",
];

fn is_keyword(w: &str) -> bool {
    let l = w.to_ascii_lowercase();
    KEYWORDS.contains(&l.as_str())
}

/// Split `text` into contiguous byte ranges covering the whole string.
pub fn tokenize(text: &str) -> Vec<(Range<usize>, Tok)> {
    let b: Vec<(usize, char)> = text.char_indices().collect();
    let end_of = |i: usize| b.get(i).map(|x| x.0).unwrap_or(text.len());
    let mut out: Vec<(Range<usize>, Tok)> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let (start, c) = b[i];
        let (j, kind) = if c == '-' && b.get(i + 1).map(|x| x.1) == Some('-') {
            let mut j = i;
            while j < b.len() && b[j].1 != '\n' {
                j += 1;
            }
            (j, Tok::Comment)
        } else if c == '/' && b.get(i + 1).map(|x| x.1) == Some('*') {
            let mut j = i + 2;
            while j < b.len() && !(b[j].1 == '/' && b[j - 1].1 == '*' && j > i + 2) {
                j += 1;
            }
            ((j + 1).min(b.len()), Tok::Comment)
        } else if c == '\'' || c == '"' || c == '`' {
            let mut j = i + 1;
            while j < b.len() {
                if b[j].1 == c {
                    if b.get(j + 1).map(|x| x.1) == Some(c) {
                        j += 2;
                        continue;
                    }
                    j += 1;
                    break;
                }
                j += 1;
            }
            (j, if c == '\'' { Tok::String } else { Tok::QuotedIdent })
        } else if c.is_ascii_digit() {
            let mut j = i;
            while j < b.len() && (b[j].1.is_ascii_digit() || b[j].1 == '.') {
                j += 1;
            }
            (j, Tok::Number)
        } else if c.is_alphabetic() || c == '_' {
            let mut j = i;
            while j < b.len() && (b[j].1.is_alphanumeric() || b[j].1 == '_') {
                j += 1;
            }
            let word = &text[start..end_of(j)];
            let next_non_space = b[j..].iter().map(|x| x.1).find(|c| !c.is_whitespace());
            let kind = if is_keyword(word) {
                Tok::Keyword
            } else if next_non_space == Some('(') {
                Tok::Function
            } else {
                Tok::Plain
            };
            (j, kind)
        } else if c.is_whitespace() {
            let mut j = i;
            while j < b.len() && b[j].1.is_whitespace() {
                j += 1;
            }
            (j, Tok::Plain)
        } else {
            (i + 1, if "(),;.*=<>+-/%|&:".contains(c) { Tok::Punct } else { Tok::Plain })
        };
        let range = start..end_of(j);
        match out.last_mut() {
            Some((r, k)) if *k == kind && matches!(kind, Tok::Plain | Tok::Punct) => r.end = range.end,
            _ => out.push((range, kind)),
        }
        i = j.max(i + 1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(s: &str) -> Vec<(&str, Tok)> {
        tokenize(s).into_iter().map(|(r, k)| (&s[r], k)).collect()
    }

    #[test]
    fn covers_every_byte_exactly_once() {
        for s in ["SELECT 'zażółć' -- gęś\nFROM \"t\" /* x */ WHERE a >= 10.5;", "", "'unterminated", "/* open", "ąęł"] {
            let toks = tokenize(s);
            let mut pos = 0;
            for (r, _) in &toks {
                assert_eq!(r.start, pos, "gap in {s:?}");
                pos = r.end;
            }
            assert_eq!(pos, s.len(), "{s:?}");
        }
    }

    #[test]
    fn classifies_tokens() {
        let k = kinds("select count(*) from t where n = 'a''b' -- hi");
        assert!(k.contains(&("select", Tok::Keyword)));
        assert!(k.contains(&("count", Tok::Function)));
        assert!(k.contains(&("'a''b'", Tok::String)));
        assert!(k.contains(&("-- hi", Tok::Comment)));
        assert!(k.iter().any(|(s, t)| *t == Tok::Plain && s.trim() == "t"));
        assert!(kinds("12.5")[0].1 == Tok::Number);
        assert!(kinds("\"My Col\"")[0].1 == Tok::QuotedIdent);
    }
}
