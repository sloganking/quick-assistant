//! `replay-wav`: one recorded question through the client's own pipeline
//! (the configured transcriber, brain and local voice), timed from the
//! moment the key would have come up. This is how to check a brain end to
//! end without pressing the key.

use crate::brain::{self, Message, TurnIo};
use crate::config::{Settings, SpeechEngine};
use anyhow::Context;
use serde_json::{json, Value};
use speakstream::ss::{SentenceAccumulator, SpeakStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

struct ReplayIo {
    started: Instant,
    filter: brain::SpokenFilter,
    sentences: SentenceAccumulator,
    synth: Option<crate::tts_local::PiperSynth>,
    speed: f32,
    out_dir: PathBuf,
    spoken: Vec<Value>,
    first_text_ms: Option<u128>,
    first_audio_ms: Option<u128>,
    reply: String,
    tools: Vec<Value>,
    failures: Vec<String>,
    tool_runner: Option<(Arc<Mutex<SpeakStream>>, flume::Sender<Message>)>,
}

impl ReplayIo {
    fn ms(&self) -> u128 {
        self.started.elapsed().as_millis()
    }

    fn speak_sentence(&mut self, sentence: String) {
        let index = self.spoken.len() + 1;
        let mut entry = json!({ "text": sentence });
        if let Some(synth) = &self.synth {
            let file = self.out_dir.join(format!("{index:02}.wav"));
            match synth
                .speak_to_file(&sentence, self.speed)
                .and_then(|tmp| Ok(std::fs::copy(tmp.path(), &file)?))
            {
                Ok(_) => {
                    let ms = self.ms();
                    self.first_audio_ms.get_or_insert(ms);
                    entry["file"] = json!(file.display().to_string());
                    entry["audio_ready_ms"] = json!(ms);
                }
                Err(e) => entry["error"] = json!(format!("{e:#}")),
            }
        }
        self.spoken.push(entry);
    }

    fn feed(&mut self, actions: Vec<brain::Speak>) {
        for action in actions {
            let done: Vec<String> = match action {
                brain::Speak::Token(t) => self.sentences.add_token(&t),
                brain::Speak::CompleteSentence => self.sentences.complete_sentence().into_iter().collect(),
            };
            for sentence in done {
                self.speak_sentence(sentence);
            }
        }
    }
}

impl TurnIo for ReplayIo {
    fn say(&mut self, text: &str) {
        let ms = self.ms();
        self.first_text_ms.get_or_insert(ms);
        print!("{text}");
        self.reply.push_str(text);
        let actions = self.filter.push(text);
        self.feed(actions);
    }
    fn new_reply(&mut self) {
        self.filter = brain::SpokenFilter::new();
    }
    fn end_sentence(&mut self) {
        self.feed(vec![brain::Speak::CompleteSentence]);
    }
    fn call_tool(&mut self, name: &str, args_json: &str) -> Option<String> {
        let ms = self.ms();
        let output = match &self.tool_runner {
            Some((speak, tx)) => crate::call_fn(name, args_json, tx.clone(), speak),
            None => Some("not run: this is a replay (pass --run-tools to run tools)".to_string()),
        };
        self.tools.push(json!({ "name": name, "arguments": args_json, "at_ms": ms, "output": output }));
        output
    }
    fn should_stop(&self) -> bool {
        false
    }
    fn fail_with_sound(&mut self, line: &str) {
        self.failures.push(line.to_string());
    }
    fn fail_out_loud(&mut self, line: &str) {
        self.failures.push(line.to_string());
        self.feed(vec![brain::Speak::Token(line.to_string()), brain::Speak::CompleteSentence]);
    }
}

/// Runs the replay and returns its report. Loading (model, voice, hello) is
/// done first and timed apart: the running client does it once at start.
pub fn run(
    settings: &Settings,
    model: &str,
    wav: &Path,
    out_dir: &Path,
    speed: f32,
    run_tools: bool,
) -> anyhow::Result<Value> {
    std::fs::create_dir_all(out_dir)?;
    let runtime = tokio::runtime::Runtime::new()?;

    let load = Instant::now();
    let transcriber = crate::build_transcriber(settings)?;
    let stt_load_ms = load.elapsed().as_millis();

    let load = Instant::now();
    let synth = match settings.tts {
        SpeechEngine::Local => Some(crate::local_piper(settings)?.0),
        SpeechEngine::Openai => None,
    };
    let tts_load_ms = load.elapsed().as_millis();

    let load = Instant::now();
    let (mut brain, brain_line) = crate::build_brain(settings, model, true);
    let hello_ms = load.elapsed().as_millis();

    let tool_runner = if run_tools {
        let _enter = runtime.enter();
        let mut speak = SpeakStream::new(async_openai::types::Voice::Echo, 1.0, false, None);
        speak.mute();
        Some((Arc::new(Mutex::new(speak)), flume::unbounded().0))
    } else {
        None
    };

    // The key comes up now.
    let started = Instant::now();
    let heard = transcriber
        .transcribe(&runtime, wav)
        .with_context(|| format!("transcribing {}", wav.display()))?;
    let stt_ms = started.elapsed().as_millis();
    println!("You: {heard}");

    let mut io = ReplayIo {
        started,
        filter: brain::SpokenFilter::new(),
        sentences: SentenceAccumulator::new(),
        synth,
        speed,
        out_dir: out_dir.to_path_buf(),
        spoken: Vec::new(),
        first_text_ms: None,
        first_audio_ms: None,
        reply: String::new(),
        tools: Vec::new(),
        failures: Vec::new(),
        tool_runner,
    };
    brain.turn(Message::User { content: heard.clone() }, &mut io);
    if let Some(last) = io.sentences.complete_sentence() {
        io.speak_sentence(last);
    }
    let done_ms = started.elapsed().as_millis();
    println!();

    Ok(json!({
        "brain": brain_line,
        "stt": transcriber.describe(),
        "tts": if io.synth.is_some() { "local Piper" } else { "not replayed (tts = openai)" },
        "loaded_ms": { "stt": stt_load_ms, "tts": tts_load_ms, "hello": hello_ms },
        "heard": heard,
        "key_up_to": {
            "transcribed_ms": stt_ms,
            "first_reply_text_ms": io.first_text_ms,
            "first_audio_ms": io.first_audio_ms,
            "turn_done_ms": done_ms,
        },
        "reply": io.reply,
        "spoken": io.spoken,
        "tools": io.tools,
        "failures": io.failures,
    }))
}
