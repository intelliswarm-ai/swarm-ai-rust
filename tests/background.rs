use serde_json::{json, Value};
use std::{
    num::NonZeroUsize,
    sync::{mpsc, Mutex},
    time::Duration,
};
use swarm_ai::{background::BackgroundRegistry, llm::Tool, subagent::Status};

#[test]
fn cancellation_is_terminal_and_each_job_notifies_once() {
    let (started, ready) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let wait = Mutex::new(wait);
    let registry = BackgroundRegistry::new(NonZeroUsize::new(1).unwrap(), move |task| {
        started.send(task.prompt.clone()).unwrap();
        if task.prompt == "first" {
            wait.lock().unwrap().recv().unwrap();
        }
        Err("provider error".into())
    })
    .unwrap();
    let (notify, events) = mpsc::channel();
    registry.on_completion(move |t| notify.send(t.id.clone()).unwrap());
    let [spawn, list, output, stop] = registry.tools();
    let invoke = |t: &dyn Tool, args: Value| t.invoke(args.as_object().unwrap()).unwrap();
    let first = registry.spawn("first").unwrap();
    ready.recv_timeout(Duration::from_secs(2)).unwrap();
    let queued: Value = serde_json::from_str(&invoke(&spawn, json!({"prompt":"queued"}))).unwrap();
    assert!(invoke(&list, json!({"status":"pending"})).contains(queued["id"].as_str().unwrap()));
    assert!(!first.await_terminal(Duration::from_millis(1)));
    for id in [&first.id, queued["id"].as_str().unwrap()] {
        assert_eq!(invoke(&stop, json!({"id":id})), r#"{"cancelled":true}"#);
        assert_eq!(invoke(&stop, json!({"id":id})), r#"{"cancelled":false}"#);
        assert!(invoke(&output, json!({"id":id})).contains("CANCELLED"));
        assert_eq!(events.recv_timeout(Duration::from_secs(2)).unwrap(), id);
    }
    let third = registry.spawn("third").unwrap();
    release.send(()).unwrap();
    assert_eq!(ready.recv_timeout(Duration::from_secs(2)).unwrap(), "third");
    assert!(third.await_terminal(Duration::from_secs(2)));
    assert_eq!(third.snapshot().0, Status::Failed);
    assert_eq!(
        events.recv_timeout(Duration::from_secs(2)).unwrap(),
        third.id
    );
    assert!(events.try_recv().is_err());
    assert!(invoke(&output, json!({"id":third.id})).contains("provider error"));
}
