use std::sync::atomic::{AtomicUsize, Ordering};
use swarm_ai::{
    calculator::Calculator,
    tool_loader::{LoadStatus, ToolLoader},
    tool_search::{CatalogEntry, ToolCatalog},
};

#[test]
fn loads_once_per_batch_and_retains_factories_after_reset() {
    let count = AtomicUsize::new(0);
    let mut catalog = ToolCatalog::default();
    for name in ["calculator", "weather"] {
        catalog
            .register_strict(CatalogEntry {
                name: name.into(),
                description: "Test tool".into(),
                keywords: vec![],
                schema_summary: String::new(),
            })
            .unwrap();
    }
    let mut loader = ToolLoader::new(&catalog);
    assert!(loader.register("absent", || Box::new(Calculator)).is_err());
    loader
        .register("calculator", || {
            count.fetch_add(1, Ordering::Relaxed);
            Box::new(Calculator)
        })
        .unwrap();
    assert_eq!(loader.request_load("absent"), LoadStatus::NotInCatalog);
    assert_eq!(
        loader.request_load("weather"),
        LoadStatus::NoCallbackRegistered
    );
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| assert_eq!(loader.request_load("calculator"), LoadStatus::Pending));
        }
    });
    assert_eq!(loader.pending_names(), ["calculator"]);
    assert_eq!(count.load(Ordering::Relaxed), 0);
    assert_eq!(loader.apply_pending().unwrap(), ["calculator"]);
    assert_eq!(loader.request_load("calculator"), LoadStatus::AlreadyLoaded);
    assert!(loader.apply_pending().unwrap().is_empty());
    assert!(loader.unload("calculator").is_some());
    loader.request_load("calculator");
    loader.reset();
    assert!(loader.pending_names().is_empty());
    loader.request_load("calculator");
    loader.apply_pending().unwrap();
    assert_eq!(count.load(Ordering::Relaxed), 2);
}
