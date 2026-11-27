//! The brain: whatever turns what you said into what you hear.
//!
//! Push-to-talk, transcription, the local tools, speech, ducking and
//! interrupt all live outside the brain and are the same for every brain.
//! A brain only gets a [`Message`] and a [`TurnIo`] to answer through.
//!
//! - [`openai::OpenAiBrain`]: OpenAI chat completions (the original client).
//! - [`http::HttpBrain`]: any agent serving the Quick Assistant brain
//!   contract (see the README), so your own agent can be the brain.

pub mod http;
// The original client is built on chat-completion `functions`, which
// async-openai marks deprecated in favour of `tools`; kept as it was.
#[allow(deprecated)]
pub mod openai;

/// Something for the brain to answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// What the user said out loud (already transcribed).
    User { content: String },
    /// Something a local tool or timer reports on its own, not the user's words
    /// (a timer went off, a speedtest finished).
    Function { fn_name: String, content: String },
}

/// What a brain may do while it answers. The client implements this once
/// (printing, speaking, running tools); tests implement it to watch a brain.
pub trait TurnIo {
    /// Speakable text as it streams in. It is printed, and spoken sentence by
    /// sentence (code blocks are shown, not read out).
    fn say(&mut self, text: &str);
    /// A sentence just ended: speak what is buffered now, without waiting
    /// for the next text (which may be seconds away).
    fn end_sentence(&mut self);
    /// A fresh reply starts (after a tool result the model writes anew).
    fn new_reply(&mut self);
    /// Runs one local tool. `None` when the tool has nothing to return now
    /// (it reports later as a [`Message::Function`]) or is unknown.
    fn call_tool(&mut self, name: &str, args_json: &str) -> Option<String>;
    /// True once the push-to-talk key was pressed during this turn: stop.
    fn should_stop(&self) -> bool;
    /// The turn failed: print `line` and play the failure sound.
    fn fail_with_sound(&mut self, line: &str);
    /// The turn failed: print `line` and speak it.
    fn fail_out_loud(&mut self, line: &str);
}

/// A brain answers one message at a time.
pub trait Brain: Send {
    /// One line naming the live brain, printed at start.
    fn describe(&self) -> String;
    /// Answers `message` through `io`. Returns when the turn is over (done,
    /// failed, timed out, or stopped by the key).
    fn turn(&mut self, message: Message, io: &mut dyn TurnIo);
}

/// One thing to do with the voice.
#[derive(Debug, Clone, PartialEq)]
pub enum Speak {
    /// Add this text to the sentence being spoken.
    Token(String),
    /// Speak whatever is buffered now.
    CompleteSentence,
}

/// Decides what of a streamed reply is read out: everything except fenced
/// code blocks, which are replaced by "See figure N" (you can read code on
/// screen; hearing it is useless).
#[derive(Debug, Default)]
pub struct SpokenFilter {
    content: String,
    inside_code_block: bool,
    last_codeblock_line: Option<usize>,
    figures: u32,
}

impl SpokenFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one streamed delta, returning what to do with the voice.
    pub fn push(&mut self, delta: &str) -> Vec<Speak> {
        self.content.push_str(delta);
        let mut out = Vec::new();

        let last_non_empty = self
            .content
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.is_empty())
            .last()
            .map(|(n, line)| (n, line.to_string()));

        if let Some((line_num, line)) = last_non_empty {
            let fresh_line = self.last_codeblock_line != Some(line_num);
            if fresh_line {
                if !self.inside_code_block {
                    if line.starts_with("```") {
                        self.inside_code_block = true;
                        self.last_codeblock_line = Some(line_num);
                        self.figures += 1;
                        out.push(Speak::Token(format!(". See figure {}... ", self.figures)));
                        out.push(Speak::CompleteSentence);
                    }
                } else if line.ends_with("```") && self.last_codeblock_line.is_some() {
                    self.inside_code_block = false;
                    self.last_codeblock_line = Some(line_num);
                }
            }
        }

        if !self.inside_code_block {
            out.push(Speak::Token(delta.to_string()));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spoken(deltas: &[&str]) -> String {
        let mut f = SpokenFilter::new();
        let mut said = String::new();
        for d in deltas {
            for s in f.push(d) {
                match s {
                    Speak::Token(t) => said.push_str(&t),
                    Speak::CompleteSentence => said.push('|'),
                }
            }
        }
        said
    }

    #[test]
    fn plain_text_is_spoken_as_it_streams() {
        assert_eq!(spoken(&["Hello ", "there."]), "Hello there.");
    }

    #[test]
    fn a_code_block_is_a_figure_not_read_aloud() {
        let said = spoken(&["Try this:\n", "```rust\n", "let x = 1;\n", "```\n", "Done."]);
        assert!(said.contains("See figure 1"), "{said}");
        assert!(!said.contains("let x"), "{said}");
        assert!(said.ends_with("Done."), "{said}");
    }

    #[test]
    fn figures_are_numbered() {
        let said = spoken(&["```\n", "a\n", "```\n", "and\n", "```\n", "b\n", "```\n"]);
        assert!(said.contains("See figure 1") && said.contains("See figure 2"), "{said}");
    }
}
