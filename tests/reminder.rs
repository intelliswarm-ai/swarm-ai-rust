use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use swarm_ai::reminder::{render_each, ReminderChannel, Severity};
#[test]
fn once_is_atomic_and_persists_across_drains() {
    let ch = Arc::new(ReminderChannel::default());
    let count = Arc::new(AtomicUsize::new(0));
    let observer = count.clone();
    let id = ch.add_listener(move |_| {
        observer.fetch_add(1, Ordering::Relaxed);
    });
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| ch.post_once("tasks", "finish", Severity::Warn).unwrap());
        }
    });
    assert_eq!(ch.pending_count(), 1);
    ch.post("tasks", "review", Severity::Info).unwrap();
    assert_eq!(
        render_each(&ch.peek()).matches("<system-reminder>").count(),
        2
    );
    assert_eq!(
        ch.prepend("continue"),
        "<system-reminder>\n[tasks WARN] finish\n[tasks] review\n</system-reminder>\n\ncontinue"
    );
    assert!(!ch.post_once("tasks", "finish", Severity::Info).unwrap());
    assert_eq!(ch.prepend("next"), "next");
    assert!(ch.remove_listener(id));
    ch.post("tasks", "later", Severity::Info).unwrap();
    assert_eq!(count.load(Ordering::Relaxed), 2);
}
