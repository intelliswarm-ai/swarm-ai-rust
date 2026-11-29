//! Marker-driven conversation turns with deterministic compaction of prior responses.
use crate::llm::{ModelAgent, TokenUsage};
use std::{collections::VecDeque, fmt::Write, num::NonZeroUsize};

pub struct CompactionConfig {
    pub preserve_recent: usize,
    pub threshold_tokens: u64,
}

pub struct ConversationResult {
    pub text: String,
    pub turns: usize,
    pub compacted_turns: usize,
    pub usage: TokenUsage,
}

fn excerpt(text: &str) -> String {
    if text.chars().count() <= 160 {
        text.to_owned()
    } else {
        text.chars().take(157).chain("...".chars()).collect()
    }
}

impl ModelAgent<'_> {
    /// Each conversation turn may use the agent's normal tool-call loop.
    pub fn run_conversation(
        &self,
        task: &str,
        limit: NonZeroUsize,
        compaction: Option<&CompactionConfig>,
    ) -> Result<ConversationResult, String> {
        let mut usage = TokenUsage::default();
        let mut history = VecDeque::<String>::new();
        let mut summary = String::new();
        let mut compacted = 0;
        for turn in 1..=limit.get() {
            let mut prompt = format!("{task}\n\nTurn {turn} of {limit}.");
            if !summary.is_empty() {
                write!(prompt, "\nEarlier turns (compacted):\n{summary}").unwrap();
            }
            for (offset, text) in history.iter().enumerate() {
                write!(
                    prompt,
                    "\nTurn {} findings:\n{text}\n",
                    compacted + offset + 1
                )
                .unwrap();
            }
            if turn == limit.get() {
                prompt.push_str("\nThis is the final turn. Synthesize the findings, complete the task and end with <DONE>.");
            } else {
                prompt.push_str(
                    "\nEnd with <CONTINUE> to take another turn, or <DONE> when finished.",
                );
            }
            let reply = self.run(&prompt)?;
            usage.prompt = usage.prompt.saturating_add(reply.usage.prompt);
            usage.completion = usage.completion.saturating_add(reply.usage.completion);
            let continued = reply.text.contains("<CONTINUE>") && !reply.text.contains("<DONE>");
            let text = reply
                .text
                .replace("<CONTINUE>", "")
                .replace("<DONE>", "")
                .trim()
                .to_owned();
            if !continued || turn == limit.get() {
                return Ok(ConversationResult {
                    text,
                    turns: turn,
                    compacted_turns: compacted,
                    usage,
                });
            }
            history.push_back(text);
            if let Some(config) = compaction {
                if usage.prompt.saturating_add(usage.completion) >= config.threshold_tokens {
                    while history.len() > config.preserve_recent {
                        let old = history.pop_front().unwrap();
                        compacted += 1;
                        let first = old
                            .lines()
                            .map(str::trim)
                            .find(|s| !s.is_empty())
                            .unwrap_or("[empty]");
                        writeln!(summary, "Turn {compacted}: {}", excerpt(first)).unwrap();
                        if let Some((_, pending)) = old.rsplit_once("\n\n") {
                            writeln!(summary, "Pending: {}", excerpt(pending.trim())).unwrap();
                        }
                    }
                }
            }
        }
        unreachable!("a conversation has at least one turn")
    }
}
