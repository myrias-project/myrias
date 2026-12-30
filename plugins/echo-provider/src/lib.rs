//! Fake `model-provider` WASM component for Phase 0 (specs 03 and 05).
wit_bindgen::generate!({
    path: "../../wit/model-provider.wit",
    world: "model-provider-plugin",
});

use exports::myrias::plugin::model_provider::{
    CapabilitySheet, CompletionOptions, CompletionResponse, Guest, Message, Usage,
};

struct EchoProvider;

impl Guest for EchoProvider {
    fn capabilities() -> CapabilitySheet {
        CapabilitySheet {
            family: "model-provider".to_string(),
            tool_calls: false,
            streaming: false,
            context_tokens: Some(4096),
            cost_model: "none".to_string(),
            confidentiality: "C0".to_string(),
        }
    }

    fn complete(
        messages: Vec<Message>,
        _options: CompletionOptions,
    ) -> Result<CompletionResponse, String> {
        let last = messages
            .last()
            .map(|m| m.content.as_str())
            .unwrap_or_default();
        let content = format!("echo: {last}");
        let input_tokens: u32 = messages
            .iter()
            .map(|m| m.content.split_whitespace().count() as u32)
            .sum();
        let output_tokens = content.split_whitespace().count() as u32;
        Ok(CompletionResponse {
            content,
            usage: Usage {
                input_tokens,
                output_tokens,
            },
        })
    }
}

export!(EchoProvider);
