//! The `openai` brain: OpenAI chat completions with the local tools, keeping
//! its own message history for the life of the process. This is the
//! original Quick Assistant behaviour, unchanged.

use super::{Brain, Message, TurnIo};
use crate::tools;
use async_openai::types::{
    ChatCompletionFunctions, ChatCompletionFunctionsArgs, ChatCompletionRequestAssistantMessageArgs,
    ChatCompletionRequestFunctionMessageArgs, ChatCompletionRequestMessage,
    ChatCompletionRequestSystemMessageArgs, ChatCompletionRequestUserMessageArgs,
    CreateChatCompletionRequestArgs, FinishReason,
};
use async_openai::{config::OpenAIConfig, Client};
use async_std::future;
use chrono::Local;
use futures::StreamExt;
use std::io::{stdout, Write};
use std::time::Duration;
use tracing::{debug, info, warn};

const SYSTEM_PROMPT: &str = "You are a desktop voice assistant. The messages you receive from the user are voice transcriptions. Your responses will be spoken out loud by a text to speech engine. You should be helpful but concise. As conversations should be a back and forth. Don't make audio clips that run on for more than 15 seconds. Also don't ask 'if I would like to know more'. If you are told to set a timer, you should always call the \"set_timer_at\" function.";

pub struct OpenAiBrain {
    client: Client<OpenAIConfig>,
    model: String,
    history: Vec<ChatCompletionRequestMessage>,
    functions: Vec<ChatCompletionFunctions>,
    runtime: tokio::runtime::Runtime,
}

/// The shared tool list as chat-completion functions.
pub fn functions() -> Vec<ChatCompletionFunctions> {
    tools::all()
        .into_iter()
        .map(|t| {
            ChatCompletionFunctionsArgs::default()
                .name(t.name)
                .description(t.description)
                .parameters(t.parameters)
                .build()
                .expect("a tool spec always builds")
        })
        .collect()
}

impl OpenAiBrain {
    pub fn new(model: String) -> Self {
        let history = vec![ChatCompletionRequestSystemMessageArgs::default()
            .content(SYSTEM_PROMPT)
            .build()
            .unwrap()
            .into()];
        Self {
            client: Client::new(),
            model,
            history,
            functions: functions(),
            runtime: tokio::runtime::Runtime::new().expect("Failed to create tokio runtime"),
        }
    }

    fn push_message(&mut self, message: Message) {
        let msg: ChatCompletionRequestMessage = match message {
            Message::User { content } => {
                println!("{}", colored::Colorize::truecolor("You: ", 0, 255, 0));
                println!("{}", content);
                info!("User transcription: \"{}\"", crate::truncate(&content, 20));
                let user_message = format!("Local Time: {}\n{}", Local::now(), content);
                ChatCompletionRequestUserMessageArgs::default()
                    .content(user_message)
                    .build()
                    .unwrap()
                    .into()
            }
            Message::Function { fn_name, content } => {
                ChatCompletionRequestFunctionMessageArgs::default()
                    .content(content)
                    .name(fn_name)
                    .build()
                    .unwrap()
                    .into()
            }
        };
        self.history.push(msg);
    }

    fn remember_reply(&mut self, content: String) {
        self.history.push(
            ChatCompletionRequestAssistantMessageArgs::default()
                .content(content)
                .build()
                .unwrap()
                .into(),
        );
    }
}

impl Brain for OpenAiBrain {
    fn describe(&self) -> String {
        format!("openai (model {})", self.model)
    }

    fn turn(&mut self, message: Message, io: &mut dyn TurnIo) {
        self.push_message(message);

        let mut displayed_ai_label = false;
        // Repeatedly create the request until it's answered (a function call
        // feeds its result back and asks again).
        'request: loop {
            debug!("Entered chat completion request loop");
            io.new_reply();
            let mut ai_content = String::new();
            let request = CreateChatCompletionRequestArgs::default()
                .model(&self.model)
                .max_tokens(512u16)
                .messages(self.history.clone())
                .functions(self.functions.clone())
                .build()
                .unwrap();

            let mut stream = match self.runtime.block_on(future::timeout(
                Duration::from_secs(15),
                self.client.chat().create_stream(request),
            )) {
                Ok(Ok(stream)) => stream,
                Ok(Err(err)) => {
                    io.fail_with_sound(&format!("Failed to create stream: {}", err));
                    break 'request;
                }
                Err(err) => {
                    io.fail_with_sound(&format!(
                        "Failed to create stream due to timeout: {:?}",
                        err
                    ));
                    break 'request;
                }
            };

            let mut fn_name = String::new();
            let mut fn_args = String::new();

            debug!("Starting AI response token generation.");
            while let Some(result) = {
                match self
                    .runtime
                    .block_on(future::timeout(Duration::from_secs(15), stream.next()))
                {
                    Ok(result) => result,
                    Err(err) => {
                        io.fail_with_sound(&format!(
                            "Failed to get response from AI due to timeout: {:?}",
                            err
                        ));
                        break 'request;
                    }
                }
            } {
                if io.should_stop() {
                    info!("AI response token generation manually stopped.");
                    // remember what the AI said so far.
                    self.remember_reply(ai_content);
                    println!();
                    break 'request;
                }

                match result {
                    Ok(response) => {
                        for chat_choice in response.choices {
                            #[allow(deprecated)]
                            if let Some(fn_call) = &chat_choice.delta.function_call {
                                if let Some(name) = &fn_call.name {
                                    fn_name = name.clone();
                                }
                                if let Some(args) = &fn_call.arguments {
                                    fn_args.push_str(args);
                                }
                            }
                            if let Some(finish_reason) = &chat_choice.finish_reason {
                                if matches!(finish_reason, FinishReason::FunctionCall) {
                                    if let Some(func_response) = io.call_tool(&fn_name, &fn_args) {
                                        self.history.push(
                                            ChatCompletionRequestFunctionMessageArgs::default()
                                                .name(fn_name.clone())
                                                .content(func_response)
                                                .build()
                                                .unwrap()
                                                .into(),
                                        );
                                        continue 'request;
                                    }
                                }
                            } else if let Some(content) = &chat_choice.delta.content {
                                if !displayed_ai_label {
                                    println!(
                                        "{}",
                                        colored::Colorize::truecolor("AI: ", 0, 0, 255)
                                    );
                                    displayed_ai_label = true;
                                }
                                ai_content += content;
                                io.say(content);
                            }
                        }
                    }
                    Err(err) => {
                        println!("error: {err}");
                        warn!("OpenAI API response error: {:?}", err);
                        if self.history.len() > 1 {
                            // remove 1 instead of 0 because the first message is a system message
                            self.history.remove(1);
                            println!(
                                "Removed message from message history. There are now {} remembered messages",
                                self.history.len()
                            );
                        }
                        continue 'request;
                    }
                }
                stdout().flush().unwrap();
            }
            println!();
            self.remember_reply(ai_content);
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shared_tool_is_offered_as_a_function() {
        let fns = functions();
        assert_eq!(fns.len(), tools::all().len());
        assert!(fns.iter().any(|f| f.name == "set_timer_at"));
    }

    #[test]
    fn describe_names_the_model() {
        let brain = OpenAiBrain::new("gpt-test".into());
        assert_eq!(brain.describe(), "openai (model gpt-test)");
    }
}
