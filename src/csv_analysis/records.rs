//! Convert record-oriented JSON and XML into the same rows as delimited input.
use super::{CsvAnalysis, MAX_BYTES};
use csv::StringRecord;
use indexmap::IndexSet;
use roxmltree::{Document, ExpandedName, Node};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

fn table(records: Vec<BTreeMap<String, String>>) -> Result<CsvAnalysis, String> {
    let headers: IndexSet<&str> = records
        .iter()
        .flat_map(|row| row.keys().map(String::as_str))
        .collect();
    if headers.is_empty() || headers.contains("") {
        return Err("structured dataset needs records with named fields".into());
    }
    // Sparse input can expand substantially when missing cells receive column positions.
    if records.len().saturating_mul(headers.len())
        > MAX_BYTES as usize / std::mem::size_of::<usize>()
    {
        return Err("structured dataset expands to too many table cells".into());
    }
    let headers: StringRecord = headers.into_iter().collect();
    let rows = records
        .into_iter()
        .map(|mut row| {
            headers
                .iter()
                .map(|name| row.remove(name).unwrap_or_default())
                .collect()
        })
        .collect();
    Ok(CsvAnalysis { headers, rows })
}

fn json_record(object: Map<String, Value>) -> BTreeMap<String, String> {
    object
        .into_iter()
        .map(|(name, value)| {
            let text = match value {
                Value::Null => String::new(),
                Value::String(text) => text,
                other => other.to_string(),
            };
            (name, text)
        })
        .collect()
}

pub(super) fn json(bytes: &[u8]) -> Result<CsvAnalysis, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("invalid JSON: {e}"))?;
    let rows = match value {
        Value::Array(rows) => rows,
        Value::Object(mut object) => {
            let arrays: Vec<_> = object
                .iter()
                .filter(|(_, v)| v.as_array().is_some_and(|a| a.iter().all(Value::is_object)))
                .map(|(k, _)| k.clone())
                .collect();
            match arrays.as_slice() {
                [] => return table(vec![json_record(object)]),
                [key] => match object.remove(key) {
                    Some(Value::Array(rows)) => rows,
                    _ => unreachable!(),
                },
                _ => {
                    return Err(
                        "JSON contains multiple record arrays; select one array as the input"
                            .into(),
                    )
                }
            }
        }
        _ => return Err("expected a JSON object or array of records".into()),
    };
    let records = rows
        .into_iter()
        .map(|row| match row {
            Value::Object(object) => Ok(json_record(object)),
            _ => Err("each JSON record must be an object".to_string()),
        })
        .collect::<Result<_, _>>()?;
    table(records)
}

fn expanded(name: ExpandedName<'_, '_>) -> String {
    match name.namespace() {
        Some(uri) => format!("{{{uri}}}{}", name.name()),
        None => name.name().into(),
    }
}

fn xml_record(node: Node<'_, '_>, source: &str) -> Result<BTreeMap<String, String>, String> {
    let mut row = BTreeMap::new();
    for attr in node.attributes() {
        let name = match attr.namespace() {
            Some(uri) => format!("@{{{uri}}}{}", attr.name()),
            None => format!("@{}", attr.name()),
        };
        row.insert(name, attr.value().into());
    }
    let mut fields: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for field in node.children().filter(Node::is_element) {
        let name = expanded(field.tag_name());
        let value = if field.attributes().len() > 0 || field.children().any(|n| n.is_element()) {
            source[field.range()].to_owned()
        } else {
            field
                .children()
                .filter(Node::is_text)
                .filter_map(|n| n.text())
                .collect::<String>()
                .trim()
                .into()
        };
        fields.entry(name).or_default().push(value);
    }
    for (name, mut values) in fields {
        let text = if values.len() == 1 {
            values.pop().unwrap()
        } else {
            serde_json::to_string(&values).map_err(|e| e.to_string())?
        };
        row.insert(name, text);
    }
    let text = node
        .children()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect::<String>();
    if !text.trim().is_empty() {
        row.insert("#text".into(), text.trim().into());
    }
    Ok(row)
}

pub(super) fn xml(bytes: &[u8]) -> Result<CsvAnalysis, String> {
    let source = std::str::from_utf8(bytes).map_err(|e| format!("expected UTF-8 XML: {e}"))?;
    let doc = Document::parse(source).map_err(|e| format!("invalid XML: {e}"))?;
    let root = doc.root_element();
    let mut records = Vec::new();
    let mut name = None;
    for node in root.children().filter(Node::is_element) {
        if name.is_some_and(|n| n != node.tag_name()) {
            return Err("XML dataset root must contain records of a single element type".into());
        }
        name = Some(node.tag_name());
        records.push(xml_record(node, source)?);
    }
    table(records)
}
