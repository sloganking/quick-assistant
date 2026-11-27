//! Which brain answers, and how speech is done: a config file plus CLI flags.
//!
//! The file is TOML at `--config <path>`, or by default
//! `<config dir>/quick-assistant/config.toml` (on Windows
//! `%APPDATA%\quick-assistant\config.toml`). Every key is optional; with no
//! file at all the client behaves exactly as it always has (the `openai`
//! brain). `--brain` on the command line beats the file.
//!
//! ```toml
//! brain = "http"                       # "openai" (default) or "http"
//! url = "http://my-agent.example:8080" # http: the brain's base URL
//! token_file = "/path/to/token"        # http: bearer token from a file...
//! # token_env = "MY_BRAIN_TOKEN"       # ...or from an env var
//! name = "laptop"                      # optional: sent as client.machine
//! ```

use anyhow::{anyhow, bail, Context};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Which brain answers a turn.
#[derive(clap::ValueEnum, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BrainKind {
    /// OpenAI chat completions with local tools (the original behaviour).
    Openai,
    /// Any agent that serves the Quick Assistant brain contract over HTTP.
    Http,
}

/// Where speech-to-text or text-to-speech runs.
#[derive(clap::ValueEnum, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SpeechEngine {
    /// On this machine: whisper.cpp for listening, Piper for speaking. Free per use.
    Local,
    /// OpenAI's Whisper and TTS APIs (metered, needs OPENAI_API_KEY).
    Openai,
}

/// How long the client waits for one http turn to finish before it gives up,
/// says so out loud, and keeps working. A brain may take a while (it might
/// have to wake up or run tools), so this is generous; `turn_timeout_secs`
/// changes it.
pub const DEFAULT_TURN_TIMEOUT_SECS: u64 = 190;

/// The config file, as written. Every field is optional.
#[derive(Deserialize, Debug, Default, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    pub brain: Option<BrainKind>,
    pub url: Option<String>,
    pub token_file: Option<PathBuf>,
    pub token_env: Option<String>,
    pub name: Option<String>,
    pub turn_timeout_secs: Option<u64>,
    /// The brain to use if the http brain does not answer `hello` at start.
    pub fallback: Option<BrainKind>,
    pub stt: Option<SpeechEngine>,
    pub tts: Option<SpeechEngine>,
    pub whisper_model: Option<PathBuf>,
    pub piper_bin: Option<PathBuf>,
    pub piper_voice: Option<PathBuf>,
}

/// Everything the http brain needs to reach its server.
#[derive(Debug, Clone, PartialEq)]
pub struct HttpConfig {
    pub url: String,
    pub token: String,
    /// Sent as `client.machine`. Never derived from the hostname.
    pub machine: Option<String>,
    pub turn_timeout: Duration,
}

/// The settled choice: which brain, and where speech runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub brain: BrainKind,
    pub http: Option<HttpConfig>,
    pub fallback: Option<BrainKind>,
    pub stt: SpeechEngine,
    pub tts: SpeechEngine,
    pub whisper_model: Option<PathBuf>,
    pub piper_bin: Option<PathBuf>,
    pub piper_voice: Option<PathBuf>,
}

impl Settings {
    /// Whether anything chosen calls OpenAI, so OPENAI_API_KEY is needed.
    pub fn needs_openai_key(&self) -> bool {
        self.brain == BrainKind::Openai
            || self.stt == SpeechEngine::Openai
            || self.tts == SpeechEngine::Openai
    }
}

/// `<config dir>/quick-assistant/config.toml`, if this OS has a config dir.
pub fn default_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("quick-assistant").join("config.toml"))
}

/// Reads the config file. An explicit path must exist; the default path may
/// be missing (that is the "no config" case).
pub fn load(explicit: Option<&Path>) -> anyhow::Result<(FileConfig, Option<PathBuf>)> {
    let (path, must_exist) = match explicit {
        Some(p) => (p.to_path_buf(), true),
        None => match default_path() {
            Some(p) => (p, false),
            None => return Ok((FileConfig::default(), None)),
        },
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let cfg = parse(&text).with_context(|| format!("in {}", path.display()))?;
            Ok((cfg, Some(path)))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !must_exist => {
            Ok((FileConfig::default(), None))
        }
        Err(e) => Err(anyhow!("cannot read config {}: {e}", path.display())),
    }
}

pub fn parse(text: &str) -> anyhow::Result<FileConfig> {
    toml::from_str(text).map_err(|e| anyhow!("bad config: {e}"))
}

/// The command-line overrides that sit on top of the file.
#[derive(Debug, Default, Clone)]
pub struct Overrides {
    pub brain: Option<BrainKind>,
    pub stt: Option<SpeechEngine>,
    pub tts: Option<SpeechEngine>,
}

/// File + flags -> one choice. `env` reads environment variables (injected for tests).
pub fn settle(
    file: &FileConfig,
    flags: &Overrides,
    env: &dyn Fn(&str) -> Option<String>,
) -> anyhow::Result<Settings> {
    let brain = flags.brain.or(file.brain).unwrap_or(BrainKind::Openai);
    // Speech follows the brain unless told otherwise: an http brain is not
    // OpenAI, so it should not quietly pay OpenAI to listen and speak.
    let speech_default = match brain {
        BrainKind::Openai => SpeechEngine::Openai,
        BrainKind::Http => SpeechEngine::Local,
    };
    let http = match brain {
        BrainKind::Openai => None,
        BrainKind::Http => Some(http_config(file, env)?),
    };
    Ok(Settings {
        brain,
        http,
        fallback: file.fallback,
        stt: flags.stt.or(file.stt).unwrap_or(speech_default),
        tts: flags.tts.or(file.tts).unwrap_or(speech_default),
        whisper_model: file.whisper_model.clone(),
        piper_bin: file.piper_bin.clone(),
        piper_voice: file.piper_voice.clone(),
    })
}

fn http_config(
    file: &FileConfig,
    env: &dyn Fn(&str) -> Option<String>,
) -> anyhow::Result<HttpConfig> {
    let url = file
        .url
        .clone()
        .context("brain = \"http\" needs `url` in the config file")?;
    let url = url.trim_end_matches('/').to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        bail!("`url` must start with http:// or https://, got {url:?}");
    }
    let token = match (&file.token_file, &file.token_env) {
        (Some(path), _) => std::fs::read_to_string(path)
            .with_context(|| format!("cannot read token_file {}", path.display()))?,
        (None, Some(var)) => env(var).with_context(|| format!("token_env {var} is not set"))?,
        (None, None) => bail!("brain = \"http\" needs `token_file` or `token_env`"),
    };
    let token = token.trim().to_string();
    if token.is_empty() {
        bail!("the brain token is empty");
    }
    Ok(HttpConfig {
        url,
        token,
        machine: file.name.clone(),
        turn_timeout: Duration::from_secs(
            file.turn_timeout_secs.unwrap_or(DEFAULT_TURN_TIMEOUT_SECS),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn no_config_is_the_openai_brain_with_openai_speech() {
        let s = settle(&FileConfig::default(), &Overrides::default(), &no_env).unwrap();
        assert_eq!(s.brain, BrainKind::Openai);
        assert_eq!((s.stt, s.tts), (SpeechEngine::Openai, SpeechEngine::Openai));
        assert!(s.http.is_none());
        assert!(s.needs_openai_key());
    }

    #[test]
    fn an_http_brain_defaults_to_local_speech_and_needs_no_openai_key() {
        let file = parse(
            "brain = \"http\"\nurl = \"http://agent.example:9/\"\ntoken_env = \"T\"\nname = \"laptop\"",
        )
        .unwrap();
        let env = |k: &str| (k == "T").then(|| " secret \n".to_string());
        let s = settle(&file, &Overrides::default(), &env).unwrap();
        assert_eq!(s.brain, BrainKind::Http);
        assert_eq!((s.stt, s.tts), (SpeechEngine::Local, SpeechEngine::Local));
        assert!(!s.needs_openai_key());
        let http = s.http.unwrap();
        assert_eq!(http.url, "http://agent.example:9");
        assert_eq!(http.token, "secret");
        assert_eq!(http.machine.as_deref(), Some("laptop"));
        assert_eq!(http.turn_timeout, Duration::from_secs(DEFAULT_TURN_TIMEOUT_SECS));
    }

    #[test]
    fn the_cli_flag_beats_the_file() {
        let file = parse("brain = \"http\"").unwrap();
        let flags = Overrides { brain: Some(BrainKind::Openai), ..Default::default() };
        let s = settle(&file, &flags, &no_env).unwrap();
        assert_eq!(s.brain, BrainKind::Openai);
    }

    #[test]
    fn the_token_file_is_read_and_trimmed() {
        let dir = tempfile::tempdir().unwrap();
        let tok = dir.path().join("tok");
        std::fs::write(&tok, "abc123\r\n").unwrap();
        let file = FileConfig {
            brain: Some(BrainKind::Http),
            url: Some("https://x.example".into()),
            token_file: Some(tok),
            ..Default::default()
        };
        let s = settle(&file, &Overrides::default(), &no_env).unwrap();
        assert_eq!(s.http.unwrap().token, "abc123");
    }

    #[test]
    fn an_http_brain_without_url_or_token_says_what_is_missing() {
        let e = settle(&parse("brain = \"http\"").unwrap(), &Overrides::default(), &no_env)
            .unwrap_err();
        assert!(e.to_string().contains("url"), "{e}");
        let e = settle(
            &parse("brain = \"http\"\nurl = \"http://x\"").unwrap(),
            &Overrides::default(),
            &no_env,
        )
        .unwrap_err();
        assert!(e.to_string().contains("token"), "{e}");
    }

    #[test]
    fn a_misspelt_key_is_an_error_not_silently_ignored() {
        assert!(parse("brian = \"http\"").is_err());
    }

    #[test]
    fn a_missing_explicit_config_is_an_error() {
        assert!(load(Some(Path::new("/definitely/not/here.toml"))).is_err());
    }
}
