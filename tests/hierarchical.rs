use swarm_ai::{
    dsl::Workflow,
    hierarchical::{select_worker, Worker},
};
#[test]
fn tools_precede_expertise_and_ties_use_java_task_hash() {
    let requested = vec!["Search".into()];
    let profiles = [
        Worker {
            id: "a",
            role: "Editor",
            goal: "draft",
            tools: &[],
        },
        Worker {
            id: "b",
            role: "Researcher",
            goal: "citations",
            tools: &requested,
        },
    ];
    let choose = |id, description, tools: &[String]| {
        select_worker(&profiles, id, description, tools).unwrap().id
    };
    assert_eq!(choose("unused", "editor", &["SEARCH".into()]), "b");
    assert_eq!(choose("unused", "draft article", &[]), "a");
    assert_eq!(choose("A", "unknown", &[]), "b");
    assert_eq!(choose("B", "unknown", &[]), "a");
}
#[test]
fn hierarchical_definition_needs_manager_and_worker() {
    let yaml="swarm:\n  process: HIERARCHICAL\n  agents: {boss: {role: Manager}}\n  tasks: {work: {description: draft}}";
    for source in [
        yaml.to_string(),
        yaml.replace("  tasks:", "  managerAgent: boss\n  tasks:"),
    ] {
        assert!(Workflow::parse(&source, &Default::default()).is_err());
    }
}
