//! CSV and JSON export of a result set.

use crate::model::{Cell, QueryOutput};
use std::io::Write;

/// Write RFC 4180 CSV (quotes, commas and newlines are escaped by the `csv` crate).
/// NULL is written as an empty field.
pub fn write_csv<W: Write>(out: &QueryOutput, w: W) -> anyhow::Result<()> {
    let mut wtr = csv::WriterBuilder::new().terminator(csv::Terminator::CRLF).from_writer(w);
    wtr.write_record(&out.columns)?;
    for row in &out.rows {
        wtr.write_record(row.iter().map(|c| neutralize_formula(c.export_text().as_ref())))?;
    }
    wtr.flush()?;
    Ok(())
}

/// Spreadsheet formula injection guard: a text cell starting with `=`, `+`, `@`
/// (or `-` followed by a non-digit) is prefixed with a single quote.
pub fn neutralize_formula(s: &str) -> String {
    let risky = match s.chars().next() {
        Some('=') | Some('+') | Some('@') | Some('\t') | Some('\r') => true,
        Some('-') => !s[1..].starts_with(|c: char| c.is_ascii_digit() || c == '.'),
        _ => false,
    };
    if risky { format!("'{s}") } else { s.to_string() }
}

pub fn cell_to_json(c: &Cell) -> serde_json::Value {
    use serde_json::Value;
    match c {
        Cell::Null => Value::Null,
        Cell::Bool(b) => Value::Bool(*b),
        Cell::Int(i) => Value::from(*i),
        Cell::Float(f) => serde_json::Number::from_f64(*f).map(Value::Number).unwrap_or_else(|| Value::String(f.to_string())),
        Cell::Num(s) => {
            let digits = s.chars().filter(|c| c.is_ascii_digit()).count();
            match (s.parse::<i64>(), s.parse::<f64>()) {
                (Ok(i), _) => Value::from(i),
                (_, Ok(f)) if f.is_finite() && digits <= 15 => {
                    serde_json::Number::from_f64(f).map(Value::Number).unwrap_or_else(|| Value::String(s.clone()))
                }
                _ => Value::String(s.clone()),
            }
        }
        Cell::Text(s) | Cell::Bytes(s) => Value::String(s.clone()),
    }
}

/// Write a JSON array of objects (column name -> value), pretty-printed.
pub fn write_json<W: Write>(out: &QueryOutput, w: W) -> anyhow::Result<()> {
    let rows: Vec<serde_json::Value> = out
        .rows
        .iter()
        .map(|r| {
            let mut m = serde_json::Map::new();
            for (name, cell) in out.columns.iter().zip(r) {
                m.insert(name.clone(), cell_to_json(cell));
            }
            serde_json::Value::Object(m)
        })
        .collect();
    serde_json::to_writer_pretty(w, &rows)?;
    Ok(())
}

pub fn to_csv_string(out: &QueryOutput) -> anyhow::Result<String> {
    let mut buf = Vec::new();
    write_csv(out, &mut buf)?;
    Ok(String::from_utf8(buf)?)
}

/// Tab-separated text, used for copying cells/rows to the clipboard.
pub fn row_to_tsv(row: &[Cell]) -> String {
    row.iter().map(|c| c.export_text().replace(['\t', '\n'], " ")).collect::<Vec<_>>().join("\t")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> QueryOutput {
        QueryOutput {
            columns: vec!["id".into(), "title".into(), "note".into()],
            rows: vec![
                vec![Cell::Int(1), Cell::Text("Dune, \"Part 1\"".into()), Cell::Null],
                vec![Cell::Int(2), Cell::Text("Line\nbreak".into()), Cell::Text("=SUM(A1)".into())],
                vec![Cell::Num("3.50".into()), Cell::Text("Zażółć gęślą jaźń".into()), Cell::Text("-5".into())],
            ],
            ..Default::default()
        }
    }

    #[test]
    fn csv_escaping() {
        let s = to_csv_string(&sample()).unwrap();
        assert!(s.starts_with("id,title,note\r\n"));
        assert!(s.contains("1,\"Dune, \"\"Part 1\"\"\",\r\n"), "quotes and commas escaped, NULL empty:\n{s}");
        assert!(s.contains("\"Line\nbreak\""), "newline kept inside quotes:\n{s}");
        assert!(s.contains("'=SUM(A1)"), "formula injection neutralised:\n{s}");
        assert!(s.contains(",-5\r\n"), "plain negative numbers untouched:\n{s}");
        assert!(s.contains("Zażółć gęślą jaźń"), "UTF-8 preserved");
    }

    #[test]
    fn csv_round_trips_through_a_reader() {
        let s = to_csv_string(&sample()).unwrap();
        let mut rdr = csv::Reader::from_reader(s.as_bytes());
        let recs: Vec<_> = rdr.records().map(|r| r.unwrap()).collect();
        assert_eq!(recs.len(), 3);
        assert_eq!(&recs[0][1], "Dune, \"Part 1\"");
        assert_eq!(&recs[1][1], "Line\nbreak");
    }

    #[test]
    fn json_types() {
        let mut buf = Vec::new();
        write_json(&sample(), &mut buf).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(v[0]["id"], 1);
        assert!(v[0]["note"].is_null());
        assert_eq!(v[2]["title"], "Zażółć gęślą jaźń");
        assert_eq!(v[2]["id"], 3.5);
    }

    #[test]
    fn tsv_flattens_tabs() {
        assert_eq!(row_to_tsv(&[Cell::Text("a\tb".into()), Cell::Int(2), Cell::Null]), "a b\t2\t");
    }
}
