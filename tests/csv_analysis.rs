use serde_json::json;
use swarm_ai::csv_analysis::CsvAnalysis;

#[test]
fn quoted_records_and_missing_cells_survive_all_five_operations() {
    let data = CsvAnalysis::parse(
        b"city,n\r\n\"North, Bay\",2\r\nSouth,4\r\nSouth,4\r\n\"East\nBay\",\r\n",
        b',',
    )
    .unwrap();
    let analyze = |args: serde_json::Value| data.analyze(args.as_object().unwrap()).unwrap();
    let summary = analyze(json!({}));
    assert_eq!(summary["row_count"], 4);
    assert_eq!(summary["duplicate_rows"], 1);
    assert_eq!(
        analyze(json!({"operation":"head","rows":1}))["rows"],
        json!([["North, Bay", "2"]])
    );
    let stats = analyze(json!({"operation":"stats","column":"n"}));
    assert_eq!(stats["missing"], 1);
    assert_eq!(stats["numeric"]["median"], 4.0);
    assert_eq!(
        analyze(json!({"operation":"count","column":"city"}))[0],
        json!(["South", 2])
    );
    assert_eq!(
        analyze(json!({"operation":"filter","column":"city","value":"BAY"}))["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
#[test]
fn rejects_bad_headers_and_ragged_records_and_accepts_tabs() {
    for input in ["", "a,a\nx,y", "a,b\nx"] {
        assert!(CsvAnalysis::parse(input.as_bytes(), b',').is_err());
    }
    let t = CsvAnalysis::parse(b"item\tprice\na\t2\nb\t4", b'\t').unwrap();
    assert_eq!(
        t.analyze(
            json!({"operation":"stats","column":"price"})
                .as_object()
                .unwrap()
        )
        .unwrap()["numeric"]["median"],
        3.0
    );
}

#[test]
fn structured_inputs_preserve_missing_nested_and_repeated_fields() {
    let dir = tempfile::tempdir().unwrap();
    for (ext, source) in [
        (
            "JSON",
            r#"{"records":[{"id":1,"n":4,"details":{"city":"Oslo"}},{"id":2,"tag":["x","y"]}]}"#,
        ),
        (
            "xml",
            r#"<rows><r id="1"><n>4</n><details><city>Oslo</city></details></r><r id="2"><tag>x</tag><tag>y</tag></r></rows>"#,
        ),
    ] {
        let path = dir.path().join(format!("data.{ext}"));
        std::fs::write(&path, source).unwrap();
        let data = CsvAnalysis::from_path(path).unwrap();
        let stats = data
            .analyze(
                json!({"operation":"stats","column":"n"})
                    .as_object()
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(stats["missing"], 1);
        assert_eq!(stats["numeric"]["mean"], 4.0);
        let sample = data
            .analyze(json!({"operation":"head"}).as_object().unwrap())
            .unwrap();
        assert!(sample["headers"]
            .as_array()
            .unwrap()
            .contains(&json!(if ext == "xml" { "@id" } else { "id" })));
        assert!(sample["rows"][0].to_string().contains("Oslo"));
        assert!(sample["rows"][1]
            .as_array()
            .unwrap()
            .contains(&json!(r#"["x","y"]"#)));
    }
}

#[test]
fn invalid_structured_files_fail_before_model_execution() {
    let dir = tempfile::tempdir().unwrap();
    for (ext, source) in [
        ("json", r#"{"a":[{}],"b":[{}]}"#),
        ("json", "[1]"),
        ("xml", "<data><a/><b/></data>"),
        ("xml", "<data>"),
    ] {
        let path = dir.path().join(format!("input.{ext}"));
        std::fs::write(&path, source).unwrap();
        assert!(CsvAnalysis::from_path(path).is_err());
    }
}
