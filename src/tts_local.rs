//! Local text to speech with Piper (https://github.com/rhasspy/piper): a
//! neural voice that runs on the CPU, many times faster than real time, with
//! no per-use cost.
//!
//! One Piper process stays running with the voice loaded: each sentence is
//! one line on its stdin, and Piper answers with the path of the wav it
//! wrote. Loading the voice once is what keeps the first word fast.

use anyhow::{anyhow, bail, Context};
use speakstream::ss::SpeechSynth;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use tempfile::{NamedTempFile, TempDir};

/// The Piper voice used when the config names none, looked for in the models
/// folder. Lessac (medium) is Piper's clearest US English voice at a size
/// (63 MB) that speaks a sentence in about a tenth of its length on a CPU.
pub const DEFAULT_PIPER_VOICE: &str = "en_US-lessac-medium.onnx";

struct Running {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    speed: f32,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Inner {
    bin: PathBuf,
    voice: PathBuf,
    out_dir: TempDir,
    running: Mutex<Option<Running>>,
}

/// A Piper voice, shared by every sentence.
#[derive(Clone)]
pub struct PiperSynth {
    inner: Arc<Inner>,
}

/// Hides the console window a child would otherwise open on Windows.
pub fn hide_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

impl PiperSynth {
    /// Starts Piper with `voice` (an `.onnx` with its `.onnx.json` beside it).
    pub fn new(bin: &Path, voice: &Path) -> anyhow::Result<Self> {
        if !voice.exists() {
            bail!("the Piper voice {} does not exist", voice.display());
        }
        let synth = Self {
            inner: Arc::new(Inner {
                bin: bin.to_path_buf(),
                voice: voice.to_path_buf(),
                out_dir: tempfile::Builder::new().prefix("quick-assistant-piper").tempdir()?,
                running: Mutex::new(None),
            }),
        };
        // Start it now so the voice is loaded before the first answer.
        let mut running = synth.inner.running.lock().unwrap();
        *running = Some(synth.spawn(1.0)?);
        drop(running);
        Ok(synth)
    }

    fn spawn(&self, speed: f32) -> anyhow::Result<Running> {
        let inner = &self.inner;
        // Piper's length scale is the inverse of speed: 0.5 is twice as fast.
        let length_scale = 1.0 / speed.clamp(0.5, 100.0);
        let mut cmd = Command::new(&inner.bin);
        cmd.arg("--model")
            .arg(&inner.voice)
            .arg("--output_dir")
            .arg(inner.out_dir.path())
            .arg("--length_scale")
            .arg(format!("{length_scale:.3}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = hide_window(&mut cmd)
            .spawn()
            .with_context(|| format!("cannot start Piper at {}", inner.bin.display()))?;
        let stdin = child.stdin.take().context("no stdin on Piper")?;
        let stdout = BufReader::new(child.stdout.take().context("no stdout on Piper")?);
        Ok(Running { child, stdin, stdout, speed })
    }

    /// Speaks one sentence into a wav file (blocking).
    pub fn speak_to_file(&self, text: &str, speed: f32) -> anyhow::Result<NamedTempFile> {
        let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            bail!("nothing to say");
        }
        let mut guard = self.inner.running.lock().unwrap_or_else(|e| e.into_inner());
        let restart = match guard.as_mut() {
            None => true,
            Some(r) => r.speed != speed || r.child.try_wait().map_or(true, |s| s.is_some()),
        };
        if restart {
            *guard = None;
            *guard = Some(self.spawn(speed)?);
        }
        let running = guard.as_mut().expect("just started");
        let answer = (|| -> anyhow::Result<PathBuf> {
            writeln!(running.stdin, "{line}")?;
            running.stdin.flush()?;
            let mut path = String::new();
            if running.stdout.read_line(&mut path)? == 0 {
                bail!("Piper exited");
            }
            Ok(PathBuf::from(path.trim()))
        })();
        let wav_path = match answer {
            Ok(p) => p,
            Err(e) => {
                *guard = None; // start a fresh Piper next time
                return Err(e);
            }
        };
        drop(guard);

        let bytes = std::fs::read(&wav_path)
            .with_context(|| format!("Piper said it wrote {}", wav_path.display()))?;
        let _ = std::fs::remove_file(&wav_path);
        let mut file = tempfile::Builder::new()
            .prefix("quick-assistant-speech")
            .suffix(".wav")
            .tempfile()?;
        file.write_all(&bytes)?;
        file.flush()?;
        Ok(file)
    }
}

impl SpeechSynth for PiperSynth {
    fn synthesize(
        &self,
        text: String,
        speed: f32,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<NamedTempFile>> {
        let me = self.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || me.speak_to_file(&text, speed))
                .await
                .map_err(|e| anyhow!("the speech task died: {e}"))?
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_voice_is_a_clear_error() {
        let e = PiperSynth::new(Path::new("piper"), Path::new("/no/such/voice.onnx"))
            .err()
            .unwrap();
        assert!(e.to_string().contains("does not exist"), "{e}");
    }

    /// Runs only where a real Piper and voice are named (QA_PIPER_BIN,
    /// QA_PIPER_VOICE): two sentences from one process, each a real wav.
    #[test]
    fn a_real_piper_speaks_sentence_after_sentence() {
        let (Ok(bin), Ok(voice)) = (std::env::var("QA_PIPER_BIN"), std::env::var("QA_PIPER_VOICE"))
        else {
            eprintln!("skipped: set QA_PIPER_BIN and QA_PIPER_VOICE to run");
            return;
        };
        let synth = PiperSynth::new(Path::new(&bin), Path::new(&voice)).unwrap();
        for text in ["Hello there.", "A second sentence."] {
            let file = synth.speak_to_file(text, 1.0).unwrap();
            let bytes = std::fs::read(file.path()).unwrap();
            assert_eq!(&bytes[..4], b"RIFF", "{text}");
            assert!(bytes.len() > 10_000, "{text}: {} bytes", bytes.len());
        }
        // A new speed restarts Piper; it still speaks.
        let file = synth.speak_to_file("Faster now.", 1.5).unwrap();
        assert!(std::fs::metadata(file.path()).unwrap().len() > 5_000);
    }
}
