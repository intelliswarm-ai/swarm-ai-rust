use std::{
    num::NonZeroUsize,
    sync::atomic::{AtomicUsize, Ordering},
};
use swarm_ai::{conversation::CompactionConfig, llm::*};

struct Script<'a> {
    replies: &'a [&'a str],
    index: AtomicUsize,
}
impl LlmClient for Script<'_> {
    fn send(&self, _: &ChatRequest) -> Result<ChatResponse, String> {
        let text = self.replies[self.index.fetch_add(1, Ordering::SeqCst)];
        Ok(ChatResponse {
            model: "fixture".into(),
            text: text.into(),
            usage: TokenUsage {
                prompt: 10,
                completion: 5,
            },
            tool_calls: vec![],
            stop_reason: StopReason::EndTurn,
        })
    }
}

#[test]
fn stopping_and_compaction_preserve_usage_across_turns() {
    for (replies, limit, expected, compacted) in [
        (&["first <CONTINUE>", "final <DONE>"][..], 5, "final", 1),
        (&["unmarked"][..], 5, "unmarked", 0),
        (&["unfinished <CONTINUE>"][..], 1, "unfinished", 0),
    ] {
        let client = Script {
            replies,
            index: AtomicUsize::new(0),
        };
        let agent = ModelAgent::new(&client, "fixture", "editor");
        let result = agent
            .run_conversation(
                "analyze",
                NonZeroUsize::new(limit).unwrap(),
                Some(&CompactionConfig {
                    preserve_recent: 0,
                    threshold_tokens: 15,
                }),
            )
            .unwrap();
        assert_eq!(result.text, expected);
        assert_eq!(result.turns, replies.len());
        assert_eq!(result.compacted_turns, compacted);
        assert_eq!(result.usage.prompt, 10 * replies.len() as u64);
        assert_eq!(result.usage.completion, 5 * replies.len() as u64);
    }
}
