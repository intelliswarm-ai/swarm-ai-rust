//! Context allocations from the Java framework model table.
#[derive(Clone, Copy, Debug)]
pub struct ModelContext {
    pub tokens: usize,
}

impl ModelContext {
    pub fn for_model(name: &str) -> Self {
        let name = name.to_lowercase();
        let table = [
            ("gpt-4o-mini", 128_000),
            ("gpt-4o", 128_000),
            ("gpt-4-turbo", 128_000),
            ("gpt-4", 8_192),
            ("gpt-3.5-turbo-16k", 16_384),
            ("gpt-3.5", 4_096),
            ("o1", 200_000),
            ("o3", 200_000),
            ("claude-3", 200_000),
            ("claude-4", 200_000),
            ("claude-2", 100_000),
            ("claude", 200_000),
            ("llama3.2", 128_000),
            ("llama-3.2", 128_000),
            ("llama3.1", 128_000),
            ("llama-3.1", 128_000),
            ("llama3", 8_192),
            ("llama-3", 8_192),
            ("llama2", 4_096),
            ("llama-2", 4_096),
            ("mistral", 32_000),
            ("mixtral", 32_000),
            ("phi3", 128_000),
            ("phi-3", 128_000),
            ("gemma", 8_192),
            ("codellama", 16_384),
            ("deepseek", 64_000),
            ("qwen", 32_000),
            ("gemini-1.5-pro", 1_000_000),
            ("gemini-1.5-flash", 1_000_000),
            ("gemini", 32_000),
        ];
        Self {
            tokens: table
                .into_iter()
                .find(|(key, _)| name.contains(key))
                .map_or(16_000, |(_, size)| size),
        }
    }
    pub fn window_chars(self) -> usize {
        self.tokens.saturating_mul(4)
    }
    pub fn system_prompt_chars(self) -> usize {
        ((self.window_chars() as u128) * 10 / 100) as usize
    }
    pub fn tool_response_chars(self) -> usize {
        ((self.window_chars() as u128) * 30 / 100) as usize
    }
    pub fn prior_context_chars(self) -> usize {
        ((self.window_chars() as u128) * 30 / 100) as usize
    }
    pub fn task_description_chars(self) -> usize {
        ((self.window_chars() as u128) * 20 / 100) as usize
    }
    pub fn memory_chars(self) -> usize {
        ((self.window_chars() as u128) * 5 / 100) as usize
    }
    pub fn knowledge_chars(self) -> usize {
        ((self.window_chars() as u128) * 10 / 100) as usize
    }
    pub fn total_prompt_chars(self) -> usize {
        ((self.window_chars() as u128) * 90 / 100) as usize
    }
}
