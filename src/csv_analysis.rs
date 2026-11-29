//! Load a tabular dataset once and expose its statistics to model-backed agents.
mod records;
use crate::llm::{Tool, ToolDefinition};
use csv::{ReaderBuilder, StringRecord, Trim};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::Read,
    path::Path,
};

const MAX_BYTES: u64 = 20 * 1024 * 1024;

pub struct CsvAnalysis {
    headers: StringRecord,
    rows: Vec<StringRecord>,
}

impl CsvAnalysis {
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("dataset exceeds 20 MiB".into());
        }
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match extension.as_str() {
            "json" => records::json(&bytes),
            "xml" => records::xml(&bytes),
            "tsv" => Self::parse(&bytes, b'\t'),
            _ => Self::parse(&bytes, b','),
        }
    }

    pub fn parse(bytes: &[u8], delimiter: u8) -> Result<Self, String> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err("dataset exceeds 20 MiB".into());
        }
        let mut reader = ReaderBuilder::new()
            .delimiter(delimiter)
            .trim(Trim::All)
            .from_reader(bytes);
        let headers = reader.headers().map_err(|e| e.to_string())?.clone();
        let mut seen = HashSet::new();
        if headers.is_empty() || headers.iter().any(|h| h.is_empty() || !seen.insert(h)) {
            return Err("expected nonempty, unique column headers".into());
        }
        let rows = reader
            .records()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(Self { headers, rows })
    }

    fn column(&self, name: &str) -> Result<usize, String> {
        self.headers
            .iter()
            .position(|h| h == name)
            .ok_or_else(|| format!("unknown column '{name}'"))
    }

    fn values(&self, i: usize) -> impl Iterator<Item = &str> {
        self.rows.iter().map(move |r| &r[i])
    }

    fn groups<'a>(values: impl Iterator<Item = &'a str>) -> Vec<(&'a str, usize)> {
        let mut counts = BTreeMap::new();
        for value in values {
            *counts.entry(value).or_default() += 1;
        }
        let mut groups: Vec<_> = counts.into_iter().collect();
        groups.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        groups
    }

    fn stats(&self, i: usize) -> Value {
        let values: Vec<_> = self.values(i).filter(|v| !v.is_empty()).collect();
        let groups = Self::groups(values.iter().copied());
        let mut stats = json!({"column":&self.headers[i],"non_empty":values.len(),"missing":self.rows.len()-values.len(),"unique":groups.len(),"sample":values.first()});
        let numbers: Option<Vec<f64>> = values
            .iter()
            .map(|v| v.parse::<f64>().ok().filter(|n| n.is_finite()))
            .collect();
        if let Some(mut ns) = numbers.filter(|n| !n.is_empty()) {
            ns.sort_by(f64::total_cmp);
            let sum = ns.iter().sum::<f64>();
            let n = ns.len();
            let mean = sum / n as f64;
            let variance = ns.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n as f64;
            stats["numeric"] = json!({"min":ns[0],"max":ns[n-1],"sum":sum,"mean":mean,"median":ns[(n-1)/2]/2.0+ns[n/2]/2.0,"population_stddev":variance.sqrt()});
        } else {
            stats["top_values"] = json!(groups.into_iter().take(5).collect::<Vec<_>>());
        }
        stats
    }

    pub fn analyze(&self, args: &Map<String, Value>) -> Result<Value, String> {
        let operation = args
            .get("operation")
            .and_then(Value::as_str)
            .unwrap_or("describe")
            .to_lowercase();
        let column = args.get("column").and_then(Value::as_str);
        let index = || self.column(column.ok_or("column is required")?);
        let headers: Vec<_> = self.headers.iter().collect();
        let table = |rows: Vec<&StringRecord>| json!({"headers":headers,"rows":rows.iter().map(|r|r.iter().collect::<Vec<_>>()).collect::<Vec<_>>()});
        match operation.as_str() {
            "head" => {
                let limit = match args.get("rows") {
                    Some(v) => v.as_u64().ok_or("rows must be a nonnegative integer")?,
                    None => 10,
                };
                Ok(table(
                    self.rows
                        .iter()
                        .take(usize::try_from(limit).unwrap_or(usize::MAX))
                        .collect(),
                ))
            }
            "filter" => {
                let i = index()?;
                let needle = args
                    .get("value")
                    .and_then(Value::as_str)
                    .ok_or("filter value is required")?
                    .to_lowercase();
                Ok(table(
                    self.rows
                        .iter()
                        .filter(|r| r[i].to_lowercase().contains(&needle))
                        .take(50)
                        .collect(),
                ))
            }
            "count" => Ok(json!(Self::groups(self.values(index()?)))),
            "stats" if column.is_some() => Ok(self.stats(index()?)),
            "stats" | "describe" => {
                let mut result = json!({"row_count":self.rows.len(),"columns":(0..headers.len()).map(|i|self.stats(i)).collect::<Vec<_>>()});
                if operation == "describe" {
                    result["preview"] = table(self.rows.iter().take(3).collect());
                    let distinct: HashSet<_> = self
                        .rows
                        .iter()
                        .map(|r| r.iter().collect::<Vec<_>>())
                        .collect();
                    result["duplicate_rows"] = (self.rows.len() - distinct.len()).into();
                }
                Ok(result)
            }
            _ => Err(format!("unknown operation '{operation}'")),
        }
    }
}

impl Tool for CsvAnalysis {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition{name:"csv_analysis".into(),description:"Analyze the selected dataset. Use describe, stats (optional column), head (optional rows), filter (column and substring value), or count (group by column).".into(),parameters:json!({"type":"object","properties":{"operation":{"type":"string","enum":["describe","stats","head","filter","count"]},"column":{"type":"string"},"rows":{"type":"integer","minimum":0},"value":{"type":"string"}}})}
    }
    fn invoke(&self, args: &Map<String, Value>) -> Result<String, String> {
        Ok(match self.analyze(args) {
            Ok(value) => value.to_string(),
            Err(error) => format!("Error: {error}"),
        })
    }
}
