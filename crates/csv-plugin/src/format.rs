//! CSV parsing, building and comparison. Nothing here knows about Drift's interfaces, so it can be
//! tested on your machine; `lib.rs` connects it to Drift.

use drift_plugin_sdk::DataValue;

/// Why CSV could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum CsvError {
    /// The text is not valid CSV. `row` is the 1-based line, counting the header.
    #[error("row {row}: {message}")]
    Malformed { row: usize, message: String },
    /// The value to write is not a list of maps.
    #[error("{0}")]
    NotRows(&'static str),
}

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Reads CSV into a list of maps, one per row, keyed by the header row.
///
/// Cells that look like numbers become numbers, so that a schema saying `type: integer` can pass.
/// An empty cell is null. Anything else, including a number with a leading zero such as a postcode,
/// stays text.
pub fn parse_csv(input: &[u8]) -> Result<DataValue, CsvError> {
    let input = input.strip_prefix(BOM).unwrap_or(input);
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(false)
        .from_reader(input);

    let headers = reader.headers().map_err(|e| malformed(&e, 1))?.clone();
    let mut rows = Vec::new();
    for (index, record) in reader.records().enumerate() {
        // Row numbers count the header, so the first data row is row 2.
        let record = record.map_err(|e| malformed(&e, index + 2))?;
        let row = headers
            .iter()
            .zip(record.iter())
            .map(|(column, cell)| (column.to_string(), cell_value(cell)))
            .collect();
        rows.push(DataValue::Map(row));
    }
    Ok(DataValue::List(rows))
}

/// The rows in a body. Drift may hand over the raw text or bytes, or a body this plugin's `parse`
/// has already turned into rows; both give the same result.
pub fn rows(body: &DataValue) -> Result<DataValue, CsvError> {
    match body {
        DataValue::String(text) => parse_csv(text.as_bytes()),
        DataValue::Bytes(bytes) => parse_csv(bytes),
        DataValue::Null => Ok(DataValue::List(Vec::new())),
        DataValue::List(_) => Ok(body.clone()),
        _ => Err(CsvError::NotRows(
            "a CSV body must be text, bytes or a list of rows",
        )),
    }
}

/// Writes a list of maps as CSV. The columns are the first row's keys, in alphabetical order.
pub fn construct_csv(rows: &DataValue) -> Result<String, CsvError> {
    let rows = rows.as_list().ok_or(CsvError::NotRows(
        "CSV can only be built from a list of rows",
    ))?;
    let mut columns: Vec<&String> = match rows.first() {
        Some(first) => first
            .as_map()
            .ok_or(CsvError::NotRows("each CSV row must be a map"))?
            .keys()
            .collect(),
        None => Vec::new(),
    };
    columns.sort();

    let mut writer = csv::WriterBuilder::new().from_writer(Vec::new());
    let write_error = |e: csv::Error| CsvError::Malformed {
        row: 0,
        message: e.to_string(),
    };
    if !columns.is_empty() {
        writer.write_record(&columns).map_err(write_error)?;
    }
    for row in rows {
        let row = row
            .as_map()
            .ok_or(CsvError::NotRows("each CSV row must be a map"))?;
        let cells = columns
            .iter()
            .map(|column| cell_text(row.get(*column).unwrap_or(&DataValue::Null)))
            .collect::<Result<Vec<_>, _>>()?;
        writer.write_record(&cells).map_err(write_error)?;
    }
    let bytes = writer.into_inner().map_err(|e| CsvError::Malformed {
        row: 0,
        message: e.to_string(),
    })?;
    String::from_utf8(bytes).map_err(|e| CsvError::Malformed {
        row: 0,
        message: e.to_string(),
    })
}

/// Compares parsed rows with the expected rows. Returns one message per difference; none means
/// they match. Only the columns in the expected rows are compared.
pub fn compare(expected: &DataValue, actual: &DataValue) -> Vec<String> {
    let (Some(expected), Some(actual)) = (expected.as_list(), actual.as_list()) else {
        return vec!["expected and actual must both be lists of rows".to_string()];
    };
    let mut mismatches = Vec::new();
    if expected.len() != actual.len() {
        mismatches.push(format!(
            "expected {} rows but got {}",
            expected.len(),
            actual.len()
        ));
    }
    for (index, (want, got)) in expected.iter().zip(actual).enumerate() {
        let Some(want) = want.as_map() else { continue };
        let mut columns: Vec<_> = want.keys().collect();
        columns.sort();
        for column in columns {
            let expected_cell = &want[column];
            let actual_cell = got.get(column).unwrap_or(&DataValue::Null);
            if expected_cell != actual_cell {
                mismatches.push(format!(
                    "row {}, column '{}': expected {} but got {}",
                    index + 1,
                    column,
                    describe(expected_cell),
                    describe(actual_cell)
                ));
            }
        }
    }
    mismatches
}

/// If a content type is `text/csv`, ignoring case and parameters such as `; charset=utf-8`.
pub fn is_csv(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("text/csv"))
}

fn malformed(error: &csv::Error, fallback_row: usize) -> CsvError {
    let row = error
        .position()
        .map(|p| p.line() as usize)
        .unwrap_or(fallback_row);
    CsvError::Malformed {
        row,
        message: error.to_string(),
    }
}

fn cell_value(cell: &str) -> DataValue {
    if cell.is_empty() {
        return DataValue::Null;
    }
    let digits = cell.strip_prefix('-').unwrap_or(cell);
    let is_integer = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'));
    if is_integer {
        if let Ok(n) = cell.parse::<i64>() {
            return DataValue::Integer(n);
        }
    }
    // A decimal has a point or an exponent, and no leading zero before the point (so "007.5" is text).
    let whole = digits.split(['.', 'e', 'E']).next().unwrap_or_default();
    let looks_decimal =
        cell.contains(['.', 'e', 'E']) && !(whole.len() > 1 && whole.starts_with('0'));
    if looks_decimal {
        if let Ok(n) = cell.parse::<f64>() {
            if n.is_finite() {
                return DataValue::Double(n);
            }
        }
    }
    DataValue::String(cell.to_string())
}

fn cell_text(value: &DataValue) -> Result<String, CsvError> {
    match value {
        DataValue::Null => Ok(String::new()),
        DataValue::String(s) => Ok(s.clone()),
        DataValue::Integer(n) => Ok(n.to_string()),
        DataValue::UInteger(n) => Ok(n.to_string()),
        DataValue::Double(n) => Ok(n.to_string()),
        DataValue::Boolean(b) => Ok(b.to_string()),
        _ => Err(CsvError::NotRows(
            "a CSV cell can only be text, a number, a boolean or empty",
        )),
    }
}

fn describe(value: &DataValue) -> String {
    match value {
        DataValue::Null => "an empty cell".to_string(),
        DataValue::String(s) => format!("'{s}'"),
        other => cell_text(other).unwrap_or_else(|_| other.type_name().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn list(v: &DataValue) -> &Vec<DataValue> {
        v.as_list().expect("a list")
    }

    fn map(pairs: &[(&str, DataValue)]) -> DataValue {
        DataValue::Map(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect::<HashMap<_, _>>(),
        )
    }

    #[test]
    fn parses_rows_into_maps_keyed_by_header() {
        let v = parse_csv(b"id,name,price\n1,Pen,1.5\n").unwrap();
        let row = &list(&v)[0];
        assert_eq!(row.get("id"), Some(&DataValue::Integer(1)));
        assert_eq!(row.get("name"), Some(&DataValue::String("Pen".into())));
        assert_eq!(row.get("price"), Some(&DataValue::Double(1.5)));
    }

    #[test]
    fn empty_cell_is_null() {
        let v = parse_csv(b"a,b\n1,\n").unwrap();
        assert_eq!(list(&v)[0].get("b"), Some(&DataValue::Null));
    }

    #[test]
    fn leading_zero_stays_a_string() {
        let v = parse_csv(b"zip\n0123\n").unwrap();
        assert_eq!(
            list(&v)[0].get("zip"),
            Some(&DataValue::String("0123".into()))
        );
    }

    #[test]
    fn parses_quoted_fields_bom_and_crlf() {
        let v = parse_csv(b"\xEF\xBB\xBFname,note\r\n\"Pen, blue\",\"line1\nline2\"\r\n").unwrap();
        let row = &list(&v)[0];
        assert_eq!(
            row.get("name").and_then(DataValue::as_string),
            Some("Pen, blue")
        );
        assert_eq!(
            row.get("note").and_then(DataValue::as_string),
            Some("line1\nline2")
        );
    }

    #[test]
    fn header_only_is_empty_list() {
        assert_eq!(parse_csv(b"id,name\n").unwrap(), DataValue::List(vec![]));
    }

    #[test]
    fn empty_body_is_empty_list() {
        assert_eq!(parse_csv(b"").unwrap(), DataValue::List(vec![]));
    }

    #[test]
    fn ragged_row_is_an_error_with_row_number() {
        let e = parse_csv(b"a,b\n1,2\n3\n").unwrap_err();
        assert!(matches!(e, CsvError::Malformed { row: 3, .. }), "{e:?}");
    }

    #[test]
    fn construct_round_trips() {
        let parsed = parse_csv(b"id,name,price\n1,Pen,1.5\n2,,4\n").unwrap();
        let text = construct_csv(&parsed).unwrap();
        assert_eq!(parse_csv(text.as_bytes()).unwrap(), parsed);
    }

    #[test]
    fn construct_orders_columns_alphabetically() {
        let v = DataValue::List(vec![map(&[
            ("b", DataValue::Integer(1)),
            ("a", DataValue::Integer(2)),
        ])]);
        assert_eq!(construct_csv(&v).unwrap(), "a,b\n2,1\n");
    }

    #[test]
    fn construct_rejects_non_list() {
        let e = construct_csv(&DataValue::String("x".into())).unwrap_err();
        assert!(matches!(e, CsvError::NotRows(_)));
    }

    #[test]
    fn compare_reports_row_and_column() {
        let expected = DataValue::List(vec![map(&[("id", DataValue::Integer(1))])]);
        let actual = DataValue::List(vec![map(&[("id", DataValue::Integer(2))])]);
        let m = compare(&expected, &actual);
        assert_eq!(m.len(), 1, "{m:?}");
        assert!(m[0].contains("row 1") && m[0].contains("id"), "{m:?}");
    }

    #[test]
    fn compare_reports_row_count() {
        let one = map(&[("id", DataValue::Integer(1))]);
        let expected = DataValue::List(vec![one.clone(), one.clone()]);
        let actual = DataValue::List(vec![one]);
        let m = compare(&expected, &actual);
        assert!(
            m.iter().any(|s| s.contains('2') && s.contains('1')),
            "{m:?}"
        );
    }

    #[test]
    fn compare_equal_is_empty() {
        let v = parse_csv(b"id\n1\n").unwrap();
        assert!(compare(&v, &v).is_empty());
    }

    #[test]
    fn rows_parses_text_and_bytes() {
        let expected = parse_csv(b"id\n1\n").unwrap();
        assert_eq!(
            rows(&DataValue::String("id\n1\n".into())).unwrap(),
            expected
        );
        assert_eq!(
            rows(&DataValue::Bytes(b"id\n1\n".to_vec())).unwrap(),
            expected
        );
    }

    #[test]
    fn rows_accepts_already_parsed_rows() {
        let parsed = parse_csv(b"id\n1\n").unwrap();
        assert_eq!(rows(&parsed).unwrap(), parsed);
    }

    #[test]
    fn rows_rejects_other_values() {
        assert!(matches!(
            rows(&DataValue::Integer(1)),
            Err(CsvError::NotRows(_))
        ));
    }

    #[test]
    fn is_csv_ignores_parameters_and_case() {
        assert!(is_csv("Text/CSV; charset=utf-8"));
        assert!(!is_csv("text/plain"));
    }
}
