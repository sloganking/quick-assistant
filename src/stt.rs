//! Speech to text: locally with whisper.cpp (default for the `http` brain,
//! free per use), or OpenAI's Whisper API (the original path).

use anyhow::{bail, Context};
use async_openai::{config::OpenAIConfig, Client};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The whisper.cpp model used when the config names none. `base.en` is the
/// measured pick: on an 8-core laptop CPU it transcribes a 5 s clip in well
/// under a second (README, "Local speech"), and it is 148 MB.
pub const DEFAULT_WHISPER_MODEL: &str = "ggml-base.en.bin";
const MODEL_BASE_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";

pub enum Transcriber {
    OpenAi(Client<OpenAIConfig>),
    #[cfg(feature = "local-stt")]
    Local(local::LocalWhisper),
}

impl Transcriber {
    pub fn openai() -> Self {
        Transcriber::OpenAi(Client::new())
    }

    /// Loads the local model (downloading the default one the first time).
    #[cfg(feature = "local-stt")]
    pub fn local(model: Option<&Path>) -> anyhow::Result<Self> {
        let path = match model {
            Some(p) => p.to_path_buf(),
            None => ensure_default_model()?,
        };
        let whisper = local::LocalWhisper::load(&path)?;
        // The first pass through whisper.cpp is several times slower than the
        // rest (measured 4.8 s vs 0.9 s on a 4.4 s clip): pay it now, on one
        // second of silence, not on the first thing the user says.
        let _ = whisper.transcribe_samples(&[0.0; 16_000]);
        Ok(Transcriber::Local(whisper))
    }

    #[cfg(not(feature = "local-stt"))]
    pub fn local(_model: Option<&Path>) -> anyhow::Result<Self> {
        bail!("this build has no local speech-to-text: rebuild with the `local-stt` feature or set stt = \"openai\"")
    }

    pub fn describe(&self) -> &'static str {
        match self {
            Transcriber::OpenAi(_) => "OpenAI Whisper API",
            #[cfg(feature = "local-stt")]
            Transcriber::Local(_) => "local whisper.cpp",
        }
    }

    /// Transcribes one recording.
    pub fn transcribe(
        &self,
        runtime: &tokio::runtime::Runtime,
        audio: &Path,
    ) -> anyhow::Result<String> {
        match self {
            Transcriber::OpenAi(client) => {
                let result = runtime.block_on(async_std::future::timeout(
                    Duration::from_secs(10),
                    crate::transcribe::transcribe(client, audio),
                ));
                match result {
                    Ok(Ok(text)) => Ok(text),
                    Ok(Err(e)) => bail!("Failed to transcribe audio: {e:?}"),
                    Err(e) => bail!("Failed to transcribe audio due to timeout: {e:?}"),
                }
            }
            #[cfg(feature = "local-stt")]
            Transcriber::Local(w) => w.transcribe_file(audio),
        }
    }
}

/// Where downloaded models live.
pub fn models_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("quick-assistant")
        .join("models")
}

fn ensure_default_model() -> anyhow::Result<PathBuf> {
    let path = models_dir().join(DEFAULT_WHISPER_MODEL);
    if path.exists() {
        return Ok(path);
    }
    std::fs::create_dir_all(models_dir())?;
    let url = format!("{MODEL_BASE_URL}{DEFAULT_WHISPER_MODEL}");
    println!("Downloading the speech model once ({DEFAULT_WHISPER_MODEL}, ~148 MB) to {}", path.display());
    let rt = tokio::runtime::Runtime::new()?;
    let bytes = rt.block_on(async {
        let resp = reqwest::get(&url).await?.error_for_status()?;
        resp.bytes().await
    })
    .with_context(|| format!("downloading {url}"))?;
    let part = path.with_extension("part");
    std::fs::write(&part, &bytes)?;
    std::fs::rename(&part, &path)?;
    Ok(path)
}

/// Reads a wav as 16 kHz mono f32, the form whisper wants.
pub fn read_wav_16k_mono(path: &Path) -> anyhow::Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<_, _>>()?
        }
    };
    let channels = spec.channels.max(1) as usize;
    let mono: Vec<f32> = samples
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .collect();
    Ok(resample(&mono, spec.sample_rate, 16_000))
}

/// Whether a recording holds nothing louder than room noise: its loudest
/// 20 ms stretch is under 0.5% of full scale RMS (room noise is ~0.1-0.3%,
/// speech 3-30%).
pub fn is_silent(samples: &[f32]) -> bool {
    const WINDOW: usize = 320; // 20 ms at 16 kHz
    const THRESHOLD: f32 = 0.005;
    samples
        .chunks(WINDOW)
        .map(|w| (w.iter().map(|s| s * s).sum::<f32>() / w.len() as f32).sqrt())
        .all(|rms| rms < THRESHOLD)
}

/// Resamples by averaging over each output sample's span of input (a box
/// low-pass, enough for speech) and interpolating when upsampling.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let out_len = ((input.len() as f64) / ratio).floor() as usize;
    (0..out_len)
        .map(|i| {
            let start = i as f64 * ratio;
            if ratio > 1.0 {
                let (a, b) = (start as usize, ((start + ratio) as usize).min(input.len()));
                let span = &input[a..b.max(a + 1).min(input.len())];
                span.iter().sum::<f32>() / span.len() as f32
            } else {
                let a = start as usize;
                let b = (a + 1).min(input.len() - 1);
                let t = (start - a as f64) as f32;
                input[a] * (1.0 - t) + input[b] * t
            }
        })
        .collect()
}

#[cfg(feature = "local-stt")]
pub mod local {
    use super::*;
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    pub struct LocalWhisper {
        ctx: WhisperContext,
        english_only: bool,
        threads: i32,
    }

    impl LocalWhisper {
        pub fn load(model: &Path) -> anyhow::Result<Self> {
            if !model.exists() {
                bail!("the whisper model {} does not exist", model.display());
            }
            whisper_rs::install_logging_hooks(); // keep whisper.cpp's chatter out of the console
            let ctx = WhisperContext::new_with_params(model, WhisperContextParameters::default())
                .map_err(|e| anyhow::anyhow!("cannot load whisper model {}: {e:?}", model.display()))?;
            let name = model.file_name().unwrap_or_default().to_string_lossy().to_string();
            let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8) as i32;
            Ok(Self { ctx, english_only: name.contains(".en"), threads })
        }

        pub fn transcribe_file(&self, audio: &Path) -> anyhow::Result<String> {
            let samples = read_wav_16k_mono(audio)?;
            if is_silent(&samples) {
                // whisper invents words from silence ("you", "Thank you."),
                // which would reach the brain as if they were said.
                return Ok(String::new());
            }
            self.transcribe_samples(&samples)
        }

        pub fn transcribe_samples(&self, samples: &[f32]) -> anyhow::Result<String> {
            // whisper.cpp wants at least ~1 s; pad short clips with silence.
            let mut padded;
            let samples = if samples.len() < 16_000 + 1_600 {
                padded = samples.to_vec();
                padded.resize(16_000 + 1_600, 0.0);
                &padded[..]
            } else {
                samples
            };
            let mut state = self
                .ctx
                .create_state()
                .map_err(|e| anyhow::anyhow!("whisper state: {e:?}"))?;
            let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
            params.set_n_threads(self.threads);
            params.set_language(Some(if self.english_only { "en" } else { "auto" }));
            params.set_print_special(false);
            params.set_print_progress(false);
            params.set_print_realtime(false);
            params.set_print_timestamps(false);
            params.set_no_context(true);
            params.set_audio_ctx(audio_ctx(samples.len()));
            state
                .full(params, samples)
                .map_err(|e| anyhow::anyhow!("whisper failed: {e:?}"))?;
            let mut text = String::new();
            for segment in state.as_iter() {
                text.push_str(&segment.to_str_lossy().map_err(|e| anyhow::anyhow!("{e:?}"))?);
            }
            Ok(clean(&text))
        }
    }

    /// The encoder window for a clip: whisper always encodes 30 s (1500
    /// frames, 50 a second) unless told less, so a 5 s question paid for 30 s
    /// (measured 9.6 s on a laptop CPU). Sized to the clip plus a second.
    pub fn audio_ctx(samples: usize) -> i32 {
        let secs = samples as f64 / 16_000.0;
        (((secs + 1.0) * 50.0).ceil() as i32 + 64).min(1500)
    }

    /// Drops whisper's non-speech markers ("[BLANK_AUDIO]", "(silence)").
    pub fn clean(text: &str) -> String {
        let mut out = String::new();
        let mut depth = 0;
        for c in text.chars() {
            match c {
                '[' | '(' => depth += 1,
                ']' | ')' if depth > 0 => depth -= 1,
                _ if depth == 0 => out.push(c),
                _ => {}
            }
        }
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_wav(path: &Path, rate: u32, channels: u16, secs: f32) {
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..(rate as f32 * secs) as usize {
            let v = ((i as f32 * 440.0 * 2.0 * std::f32::consts::PI / rate as f32).sin() * 8000.0) as i16;
            for _ in 0..channels {
                w.write_sample(v).unwrap();
            }
        }
        w.finalize().unwrap();
    }

    #[test]
    fn a_48k_stereo_recording_becomes_16k_mono() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        write_wav(&p, 48_000, 2, 1.0);
        let s = read_wav_16k_mono(&p).unwrap();
        assert_eq!(s.len(), 16_000);
        let peak = s.iter().cloned().fold(0.0f32, f32::max);
        assert!(peak > 0.2 && peak <= 1.0, "peak {peak}");
    }

    #[test]
    fn silence_and_hiss_are_silent_but_a_voice_is_not() {
        assert!(is_silent(&vec![0.0; 16_000]));
        let hiss: Vec<f32> = (0..16_000).map(|i| ((i * 7919 % 200) as f32 - 100.0) / 20_000.0).collect();
        assert!(is_silent(&hiss));
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("tone.wav");
        write_wav(&p, 16_000, 1, 0.5);
        assert!(!is_silent(&read_wav_16k_mono(&p).unwrap()));
    }

    #[test]
    fn resample_keeps_length_proportional() {
        assert_eq!(resample(&vec![0.0; 44_100], 44_100, 16_000).len(), 16_000);
        assert_eq!(resample(&vec![0.5; 8_000], 8_000, 16_000).len(), 16_000);
        assert_eq!(resample(&[0.25; 10], 16_000, 16_000), vec![0.25; 10]);
    }

    #[cfg(feature = "local-stt")]
    #[test]
    fn the_encoder_window_follows_the_clip_and_caps_at_30_s() {
        assert_eq!(local::audio_ctx(16_000 * 5), 364);
        assert_eq!(local::audio_ctx(16_000 * 60), 1500);
    }

    #[cfg(feature = "local-stt")]
    #[test]
    fn non_speech_markers_are_dropped() {
        assert_eq!(local::clean(" [BLANK_AUDIO] "), "");
        assert_eq!(local::clean(" Hello (coughs) there. "), "Hello there.");
    }

    #[cfg(feature = "local-stt")]
    #[test]
    fn a_missing_model_is_a_clear_error() {
        let e = local::LocalWhisper::load(Path::new("/no/such/model.bin")).err().unwrap();
        assert!(e.to_string().contains("does not exist"), "{e}");
    }

    /// Runs only where a real model and a spoken wav are named
    /// (QA_WHISPER_MODEL, QA_SPEECH_WAV, QA_SPEECH_WORD: a word that must be heard).
    #[cfg(feature = "local-stt")]
    #[test]
    fn a_real_model_hears_real_speech() {
        let (Ok(model), Ok(wav), Ok(word)) = (
            std::env::var("QA_WHISPER_MODEL"),
            std::env::var("QA_SPEECH_WAV"),
            std::env::var("QA_SPEECH_WORD"),
        ) else {
            eprintln!("skipped: set QA_WHISPER_MODEL, QA_SPEECH_WAV and QA_SPEECH_WORD to run");
            return;
        };
        let w = local::LocalWhisper::load(Path::new(&model)).unwrap();
        let text = w.transcribe_file(Path::new(&wav)).unwrap();
        assert!(text.to_lowercase().contains(&word.to_lowercase()), "heard: {text}");
    }
}
