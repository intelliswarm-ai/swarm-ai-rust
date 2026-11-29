use swarm_ai::{
    plan::PlanEntry,
    task_list::{TaskItem, TaskList},
};
#[test]
fn renders_nested_active_completed_and_superseded_tasks() {
    let mut list = TaskList::default();
    list.channel
        .append(PlanEntry::proposed("other", "user", "unrelated").unwrap())
        .unwrap();
    list.create(TaskItem::new("Plan release"), Some("root"))
        .unwrap();
    let mut child = TaskItem::new("Check build");
    child.parent_task_id = Some("root".into());
    child.active_form = Some("Checking build".into());
    list.create(child, Some("child")).unwrap();
    list.start("child").unwrap();
    assert_eq!(
        list.render("## Tasks", false),
        "## Tasks\n\n- [ ] Plan release\n  - [~] Checking build\n"
    );
    list.complete("child", Some("passed")).unwrap();
    assert!(list.start("child").is_err());
    let replacement = list
        .supersede("root", TaskItem::new("Plan rollout"))
        .unwrap();
    list.cancel(&replacement, "deferred").unwrap();
    assert_eq!(
        list.render("Tasks", false),
        "Tasks\n\n- [x] Check build — passed\n- [-] Plan rollout *(cancelled: deferred)*\n"
    );
    assert!(list
        .render("Tasks", true)
        .contains("*(superseded)*\n  - [x]"));
    assert!(list.start("other").is_err());
}
