use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use swarm_ai::{governance::*, llm::*};

#[test]
fn hook_rewrites_before_send_and_short_circuits_on_veto() {
    struct Client(AtomicUsize);
    impl LlmClient for Client {
        fn send(&self, r: &ChatRequest) -> Result<ChatResponse, String> {
            self.0.fetch_add(1, Ordering::Relaxed);
            assert_eq!(r.messages.last().unwrap().content, "redacted");
            Ok(ChatResponse {
                model: "test".into(),
                text: "ok".into(),
                usage: Default::default(),
                tool_calls: vec![],
                stop_reason: StopReason::EndTurn,
            })
        }
    }
    let client = Client(AtomicUsize::new(0));
    let mut hooks = PromptHooks::default();
    hooks.register(|text| match text {
        "private" => HookResult::Modify {
            prompt: "redacted".into(),
            reason: "sensitive".into(),
        },
        "review" => HookResult::Ask("approve?".into()),
        _ => HookResult::Block("veto".into()),
    });
    hooks.register(|_| panic!("hook ran after a terminal decision"));
    let mut agent = ModelAgent::new(&client, "test", "instructions");
    agent.prompt_hooks = Some(&hooks);
    assert_eq!(agent.run("private").unwrap().text, "ok");
    assert!(agent.run("review").unwrap_err().contains("approve?"));
    assert!(agent.run("blocked").unwrap_err().contains("veto"));
    assert_eq!(client.0.load(Ordering::Relaxed), 1);
}

#[test]
fn settings_precedence_is_independent_of_insertion_order_and_overrides_win() {
    let mut merger = SettingsMerger::default();
    merger.set(
        Layer::Project,
        json!({"a":{"b":{"c":1}}}).as_object().unwrap().clone(),
    );
    merger.set(
        Layer::Machine,
        json!({"a":{"b":{"c":0,"d":[2]}}})
            .as_object()
            .unwrap()
            .clone(),
    );
    let merged = merger.merge();
    assert_eq!(merged["a.b.c"], (json!(1), Layer::Project));
    assert_eq!(merged["a.b.d"], (json!([2]), Layer::Machine));
    let mut classifier = ToolRiskClassifier::default();
    let args = json!({"path":"example"});
    let args = args.as_object().unwrap();
    assert_eq!(classifier.classify("custom", args), Tier::Mutation);
    assert_eq!(classifier.classify("GET_DELETE", args), Tier::Destructive);
    classifier.set_override("get_Delete", Tier::ReadOnly);
    assert_eq!(classifier.classify("GET_DELETE", args), Tier::ReadOnly);
}
