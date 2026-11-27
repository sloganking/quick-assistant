use crate::config::{BrainKind, SpeechEngine};
use crate::{SubCommands, VoiceEnum};
use std::path::PathBuf;
use clap::Parser;

#[derive(Parser, Debug)]
#[command(version)]
pub struct Opt {
    /// The audio device to use for recording. Leaving this blank will use the default device.
    #[arg(long, default_value_t = String::from("default"))]
    pub device: String,

    /// Your OpenAI API key.
    #[arg(long)]
    pub api_key: Option<String>,

    /// The push-to-talk key used to activate the microphone.
    #[arg(long)]
    pub ptt_key: Option<easy_rdev_key::PTTKey>,

    /// The push-to-talk key as a special keycode.
    /// Use this if you want to use a key that is not supported by the `PTTKey` enum.
    /// You can find out what number to pass for your key by running the `ShowKeyPresses` subcommand.
    /// This option conflicts with `--ptt_key`.
    #[arg(long, conflicts_with("ptt_key"))]
    pub special_ptt_key: Option<u32>,

    /// How fast the AI speaks, with 1.0 as normal speed.
    /// The value must be between 0.5 (slowest) and 100.0 (fastest).
    #[arg(long, default_value_t = 1.0)]
    pub speech_speed: f32,

    /// Play a ticking sound while the AI is converting text to speech.
    #[arg(long)]
    pub tick: bool,

    /// Duck other application audio while the assistant is speaking.
    #[arg(long)]
    pub duck: bool,

    /// Duck other application audio while the push-to-talk key is held down.
    #[arg(long)]
    pub duck_ptt: bool,

    /// Start with the AI voice muted.
    #[arg(long)]
    pub mute: bool,

    /// The voice that the AI will use to speak.
    /// Choose from a list of available voices to customize the output.
    #[arg(long)]
    pub ai_voice: Option<VoiceEnum>,

    /// The language model used to generate responses.
    /// Specify the name of the language model. For a list of available models, visit:
    /// https://platform.openai.com/docs/models/.
    /// Defaults to "gpt-4.1".
    #[arg(long, default_value_t = String::from("gpt-4.1"))]
    pub model: String,

    /// The config file (TOML) that picks the brain and speech engines.
    /// Defaults to <config dir>/quick-assistant/config.toml; see the README.
    #[arg(long)]
    pub config: Option<PathBuf>,

    /// Which brain answers: `openai` (default) or `http` (your own agent,
    /// set up in the config file). Beats the config file.
    #[arg(long, value_enum)]
    pub brain: Option<BrainKind>,

    /// Where speech-to-text runs. Default: `local` for the http brain, `openai` for openai.
    #[arg(long, value_enum)]
    pub stt: Option<SpeechEngine>,

    /// Where text-to-speech runs. Default: `local` for the http brain, `openai` for openai.
    #[arg(long, value_enum)]
    pub tts: Option<SpeechEngine>,

    #[clap(subcommand)]
    pub subcommands: Option<SubCommands>,
}
