//! The `http` brain: any agent that serves the Quick Assistant brain contract
//! (README, "Plug in your own brain"). The client sends what you said, speaks
//! the streamed reply sentence by sentence, runs the local tools the agent
//! asks for, and stops at once when you press the key again.

use super::{Brain, Message, TurnIo};
use crate::config::HttpConfig;
use crate::tools;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{stdout, Write};
use std::time::{Duration, Instant};
use tracing::{info, warn};

/// The contract version this client speaks.
pub const CONTRACT: u32 = 1;
/// The `client.name` a person's turns carry.
pub const CLIENT_NAME: &str = "quick-assistant";
/// The `client.name` a scripted run (`replay-wav`) carries, so a brain can
/// tell a test from a person speaking.
pub const PROBE_CLIENT_NAME: &str = "quick-assistant-probe";

/// How long `hello` may take at start.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// How long posting a tool result may take.
const TOOL_RESULT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the (fire-and-forget) cancel post may take.
const CANCEL_TIMEOUT: Duration = Duration::from_secs(2);
/// How often a waiting turn looks at the key and the clock.
const POLL: Duration = Duration::from_millis(50);

/// The brain's answer to `GET /v1/hello`.
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct Hello {
    pub name: String,
    pub contract: u32,
    #[serde(default)]
    pub tools: bool,
}

pub struct HttpBrain {
    cfg: HttpConfig,
    session: String,
    client_name: &'static str,
    http: reqwest::Client,
    runtime: tokio::runtime::Runtime,
    hello: Option<Hello>,
}

impl HttpBrain {
    pub fn new(cfg: HttpConfig) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("Failed to create tokio runtime");
        Self {
            cfg,
            session: format!("qa-{}", uuid::Uuid::new_v4().simple()),
            client_name: CLIENT_NAME,
            http: reqwest::Client::new(),
            runtime,
            hello: None,
        }
    }

    /// Marks every turn as a scripted test rather than a person speaking.
    pub fn into_probe(mut self) -> Self {
        self.client_name = PROBE_CLIENT_NAME;
        self
    }

    #[cfg(test)]
    pub fn session(&self) -> &str {
        &self.session
    }

    /// Calls `GET /v1/hello`, remembering the answer for [`Brain::describe`].
    pub fn hello(&mut self) -> anyhow::Result<Hello> {
        let req = self
            .http
            .get(format!("{}/v1/hello", self.cfg.url))
            .bearer_auth(&self.cfg.token)
            .timeout(HELLO_TIMEOUT);
        let hello = self.runtime.block_on(async move {
            let resp = req.send().await?;
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                anyhow::bail!("HTTP {status}: {}", crate::truncate(body.trim(), 200));
            }
            Ok(resp.json::<Hello>().await?)
        })?;
        if hello.contract != CONTRACT {
            warn!("brain speaks contract {}, client speaks {}", hello.contract, CONTRACT);
        }
        self.hello = Some(hello.clone());
        Ok(hello)
    }

    fn brain_name(&self) -> String {
        self.hello
            .as_ref()
            .map(|h| h.name.clone())
            .unwrap_or_else(|| "the brain".to_string())
    }

    fn turn_body(&self, text: &str, spoken: bool) -> Value {
        let offer_tools = self.hello.as_ref().is_none_or(|h| h.tools);
        let tools: Vec<Value> = if offer_tools {
            tools::all().iter().map(|t| t.to_contract_json()).collect()
        } else {
            Vec::new()
        };
        json!({
            "session": self.session,
            "text": text,
            "spoken": spoken,
            "client": {
                "name": self.client_name,
                "version": env!("CARGO_PKG_VERSION"),
                "machine": self.cfg.machine,
            },
            "tools": tools,
        })
    }

    /// Tells the brain the user interrupted. Never waited on: the voice has
    /// already stopped, and a brain that does not answer changes nothing.
    fn cancel(&self) {
        let req = self
            .http
            .post(format!("{}/v1/cancel", self.cfg.url))
            .bearer_auth(&self.cfg.token)
            .timeout(CANCEL_TIMEOUT)
            .json(&json!({ "session": self.session }));
        self.runtime.spawn(async move {
            if let Err(e) = req.send().await {
                warn!("cancel post failed: {e}");
            }
        });
    }

    fn post_tool_result(&self, id: &str, result: Result<String, String>) {
        let body = match result {
            Ok(output) => json!({ "session": self.session, "id": id, "output": output }),
            Err(error) => json!({ "session": self.session, "id": id, "error": error }),
        };
        let req = self
            .http
            .post(format!("{}/v1/tool_result", self.cfg.url))
            .bearer_auth(&self.cfg.token)
            .timeout(TOOL_RESULT_TIMEOUT)
            .json(&body);
        match self.runtime.block_on(async move { req.send().await }) {
            Ok(resp) if resp.status().is_success() => {}
            Ok(resp) => crate::println_error(&format!(
                "The brain refused the tool result: HTTP {}",
                resp.status()
            )),
            Err(e) => crate::println_error(&format!("Failed to send the tool result: {e}")),
        }
    }

    fn run_tool_call(&self, data: &str, io: &mut dyn TurnIo) {
        #[derive(Deserialize)]
        struct ToolCall {
            id: String,
            name: String,
            #[serde(default)]
            arguments: Value,
        }
        let call: ToolCall = match serde_json::from_str(data) {
            Ok(c) => c,
            Err(e) => {
                crate::println_error(&format!("The brain sent a tool call this client cannot read: {e}"));
                return;
            }
        };
        let result = if !tools::is_offered(&call.name) {
            Err(format!("{} is not a tool this client offered", call.name))
        } else {
            let args = match &call.arguments {
                Value::Null => "{}".to_string(),
                v => v.to_string(),
            };
            Ok(io.call_tool(&call.name, &args).unwrap_or_else(|| {
                "The tool started and returned nothing yet; if it reports later, that arrives as a separate turn.".to_string()
            }))
        };
        self.post_tool_result(&call.id, result);
    }
}

/// Why a turn's stream ended.
enum StreamEnd {
    Done,
    Failed(String),
    Stopped,
}

impl Brain for HttpBrain {
    fn describe(&self) -> String {
        match &self.hello {
            Some(h) => format!(
                "http -> {} at {} (contract {}, tools {})",
                h.name,
                self.cfg.url,
                h.contract,
                if h.tools { "on" } else { "off" }
            ),
            None => format!("http at {} (it did not answer hello)", self.cfg.url),
        }
    }

    fn turn(&mut self, message: Message, io: &mut dyn TurnIo) {
        let (text, spoken) = match message {
            Message::User { content } => {
                println!("{}", colored::Colorize::truecolor("You: ", 0, 255, 0));
                println!("{}", content);
                info!("User transcription: \"{}\"", crate::truncate(&content, 20));
                (content, true)
            }
            Message::Function { fn_name, content } => (format!("[{fn_name}] {content}"), false),
        };
        io.new_reply();
        let bound = self.cfg.turn_timeout;
        let deadline = Instant::now() + bound;
        let name = self.brain_name();

        let send = self
            .http
            .post(format!("{}/v1/turn", self.cfg.url))
            .bearer_auth(&self.cfg.token)
            .header("Accept", "text/event-stream")
            .json(&self.turn_body(&text, spoken));
        let mut send = Box::pin(async move { send.send().await });

        // Wait for the response head, watching the key and the clock.
        let resp = loop {
            if io.should_stop() {
                self.cancel();
                return;
            }
            if Instant::now() >= deadline {
                io.fail_out_loud(&format!("No answer from {name} in {} seconds.", bound.as_secs()));
                self.cancel();
                return;
            }
            match self.runtime.block_on(async { tokio::time::timeout(POLL, &mut send).await }) {
                Err(_) => continue,
                Ok(Ok(resp)) => break resp,
                Ok(Err(e)) => {
                    warn!("turn request failed: {e:?}");
                    io.fail_out_loud(&format!("I could not reach {name}."));
                    return;
                }
            }
        };
        let status = resp.status();
        if !status.is_success() {
            let body = self.runtime.block_on(resp.text()).unwrap_or_default();
            crate::println_error(&format!("{name} refused the turn: HTTP {status}: {}", body.trim()));
            io.fail_out_loud(&format!("{name} refused that, with HTTP {}.", status.as_u16()));
            return;
        }

        let mut stream = resp.bytes_stream();
        let mut parser = SseParser::new();
        let mut displayed_label = false;
        let mut after_sentence_end = false;
        let end = 'stream: loop {
            if io.should_stop() {
                break StreamEnd::Stopped;
            }
            if Instant::now() >= deadline {
                break StreamEnd::Failed(format!(
                    "No answer from {name} in {} seconds.",
                    bound.as_secs()
                ));
            }
            let chunk = match self.runtime.block_on(async { tokio::time::timeout(POLL, stream.next()).await }) {
                Err(_) => continue,
                Ok(None) => break StreamEnd::Failed(format!("{name}'s answer was cut off.")),
                Ok(Some(Err(e))) => {
                    warn!("turn stream failed: {e:?}");
                    break StreamEnd::Failed(format!("I lost the connection to {name}."));
                }
                Ok(Some(Ok(chunk))) => chunk,
            };
            for event in parser.feed(&chunk) {
                // A key press between events stops the rest of this chunk too.
                if io.should_stop() {
                    break 'stream StreamEnd::Stopped;
                }
                match event.event.as_str() {
                    "delta" => {
                        let mut text = serde_json::from_str::<Value>(&event.data)
                            .ok()
                            .and_then(|v| v["text"].as_str().map(str::to_string))
                            .unwrap_or_default();
                        if text.is_empty() {
                            continue;
                        }
                        // "On it." then "Your..." must not read "On it.Your".
                        if after_sentence_end && !text.starts_with(char::is_whitespace) {
                            text.insert(0, ' ');
                        }
                        if !displayed_label {
                            println!("{}", colored::Colorize::truecolor("AI: ", 0, 0, 255));
                            displayed_label = true;
                        }
                        io.say(&text);
                        // A delta that ends a sentence is spoken now: an
                        // honest "On it." must not wait for the answer.
                        after_sentence_end = text.trim_end().ends_with(['.', '!', '?']);
                        if after_sentence_end && !io.should_stop() {
                            io.end_sentence();
                        }
                        let _ = stdout().flush();
                    }
                    "tool_call" => self.run_tool_call(&event.data, io),
                    "done" => break 'stream StreamEnd::Done,
                    "error" => {
                        let message = serde_json::from_str::<Value>(&event.data)
                            .ok()
                            .and_then(|v| v["message"].as_str().map(str::to_string))
                            .unwrap_or_else(|| "no reason given".to_string());
                        crate::println_error(&format!("{name} reported an error: {message}"));
                        break 'stream StreamEnd::Failed(format!(
                            "{name} had a problem: {}",
                            crate::truncate(&message, 140)
                        ));
                    }
                    // Unknown events are ignored, so a brain can add new ones.
                    _ => {}
                }
            }
        };
        println!();
        match end {
            StreamEnd::Done => {}
            StreamEnd::Stopped => {
                info!("http turn stopped by the push-to-talk key");
                self.cancel();
            }
            StreamEnd::Failed(line) => {
                io.fail_out_loud(&line);
                self.cancel();
            }
        }
    }
}

/// One server-sent event.
#[derive(Debug, Clone, PartialEq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

/// Turns a `text/event-stream` body, arriving in arbitrary chunks, into events.
#[derive(Debug, Default)]
pub struct SseParser {
    buf: Vec<u8>,
    event: String,
    data: Vec<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8_lossy(&line).into_owned();
            if line.is_empty() {
                if !self.data.is_empty() || !self.event.is_empty() {
                    let event = std::mem::take(&mut self.event);
                    out.push(SseEvent {
                        event: if event.is_empty() { "message".into() } else { event },
                        data: std::mem::take(&mut self.data).join("\n"),
                    });
                }
                continue;
            }
            if line.starts_with(':') {
                continue; // a comment / keep-alive
            }
            let (field, value) = match line.split_once(':') {
                Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
                None => (line.as_str(), ""),
            };
            match field {
                "event" => self.event = value.to_string(),
                "data" => self.data.push(value.to_string()),
                _ => {}
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
