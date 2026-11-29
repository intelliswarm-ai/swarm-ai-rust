use swarm_ai::tool_search::{CatalogEntry, ToolCatalog};
fn entry(name: &str) -> CatalogEntry {
    CatalogEntry {
        name: name.into(),
        description: "csv reader".into(),
        keywords: vec!["data".into()],
        schema_summary: String::new(),
    }
}
#[test]
fn weighted_matches_preserve_registration_order_and_apply_bonus() {
    let mut cat = ToolCatalog::default();
    cat.register_strict(entry("csv_a")).unwrap();
    cat.register_strict(entry("csv_b")).unwrap();
    assert!(cat.register_strict(entry("csv_a")).is_err());
    cat.register(entry("csv_a")).unwrap();
    let found = cat.search("the CSV data", 2);
    assert_eq!(
        found
            .iter()
            .map(|m| (m.entry.name.as_str(), m.score))
            .collect::<Vec<_>>(),
        [("csv_a", 7), ("csv_b", 7)]
    );
    assert!(cat.search("the and", 2).is_empty());
    cat.unregister("csv_a").unwrap();
    assert_eq!(cat.search("dataset", 1)[0].entry.name, "csv_b");
}
