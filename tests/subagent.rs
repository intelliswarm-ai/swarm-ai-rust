use std::{
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};
use swarm_ai::{
    llm::{ChatRequest, ChatResponse, LlmClient},
    plan::{PlanChannel, PlanEntry},
    subagent::{Status, SubagentSpawner, SubagentSpec},
};
struct WaitingClient {
    started: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}
impl LlmClient for WaitingClient {
    fn send(&self, _: &ChatRequest) -> Result<ChatResponse, String> {
        self.started.send(()).unwrap();
        self.release.lock().unwrap().recv().unwrap();
        Err("provider error".into())
    }
}
#[test]
fn timeout_and_cancellation_preserve_terminal_result_and_attachment() {
    for cancel in [false, true] {
        let (start_tx, start_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let client = WaitingClient {
            started: start_tx,
            release: Mutex::new(release_rx),
        };
        let spawner = SubagentSpawner::new(Arc::new(client), "model");
        let mut spec = SubagentSpec::new("audit");
        spec.timeout = Duration::from_millis(10);
        spec.attach_to = Some("entry".into());
        let mut worker = spawner.spawn(spec).unwrap();
        start_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(worker.status(), Status::Running);
        if cancel {
            worker.cancel();
        }
        let mut channel = PlanChannel::default();
        channel
            .append(PlanEntry::proposed("entry", "test", "action").unwrap())
            .unwrap();
        let result = worker.await_and_attach(Duration::ZERO, &mut channel);
        release_tx.send(()).unwrap();
        assert_eq!(
            result.status,
            if cancel {
                Status::Cancelled
            } else {
                Status::TimedOut
            }
        );
        worker.cancel();
        assert_eq!(worker.await_result(Duration::ZERO).status, result.status);
        assert_eq!(
            channel.plan().by_id("entry").unwrap().metadata["subagent.subagent"]["id"],
            result.id
        );
    }
}
