# Quick Assistant

```
   ____        _      __      ___              _      __              __
  / __ \__  __(_)____/ /__   /   |  __________(_)____/ /_____ _____  / /_
 / / / / / / / / ___/ //_/  / /| | / ___/ ___/ / ___/ __/ __ `/ __ \/ __/
/ /_/ / /_/ / / /__/ ,<    / ___ |(__  |__  ) (__  ) /_/ /_/ / / / / /_
\___\_\__,_/_/\___/_/|_|  /_/  |_/____/____/_/____/\__/\__,_/_/ /_/\__/
```

[![Build Status](https://github.com/sloganking/quick-assistant/actions/workflows/rust.yml/badge.svg)](https://github.com/sloganking/quick-assistant/actions/workflows/rust.yml)

A push-to-talk AI voice assistant for your desktop.

quick-assistant is a CLI program for your desktop. It lets you hold a key and talk to a GPT-4 Turbo–powered assistant anytime. Responses come in text and voice, so conversations feel natural. The AI can be interrupted mid-sentence when you need to redirect it.

https://github.com/sloganking/quick-assistant/assets/16965931/a0c7469a-2c64-46e5-9ee9-dd9f9d56ea95

## Features

- 🌞 **Screen brightness** control
- 🔊 **System volume** adjustment (Windows only)
- ⏯️ **Media playback** commands
- 🚀 **Launch applications** from voice
- 📑 **Display log files** for troubleshooting
- 🖥️ **Get system info** on demand
- 🗑️ **List and kill processes** by voice
- 🌐 **Run internet speed tests**
- 📋 **Set the clipboard** contents
- 📋 **Get the clipboard** contents
- 📋 **Paste clipboard in chunks** - splits large clipboard content into smaller chunks and sends each as a separate message, with optional Discord markdown formatting (quotes or code blocks)
- 🔳 **Copy text as a QR code image** to the clipboard
- ⏱️ **Timers** with alarm sounds
- 🎙️ **Change voice** or speaking speed on the fly
- 🔕 **Mute/unmute** the voice output
- 💸 **Open OpenAI billing** page in the browser
- 🧠 **Pluggable brain**: OpenAI, or your own agent over a small HTTP contract, with local speech

## Choose the brain

Quick Assistant's push-to-talk, local tools, speech, ducking and interrupt are
the same whoever answers. **The brain is pluggable**:

| brain | who answers | listening / speaking by default |
|---|---|---|
| `openai` (default) | OpenAI chat completions, with memory for the session | OpenAI Whisper / OpenAI TTS |
| `http` | **any agent you run**, over the small contract below | local whisper.cpp / local Piper (no per-use cost) |

Pick it with `--brain openai|http`, or in the config file (`--config <path>`,
default `~/.config/quick-assistant/config.toml`, on Windows
`%APPDATA%\quick-assistant\config.toml`). The flag beats the file. At start
the client prints one line naming the live brain, how it listens and how it
speaks.

Point it at your own agent with a config like this:

```toml
brain = "http"
url = "http://127.0.0.1:8765"   # your agent's base URL
token_file = "/path/to/token"   # or: token_env = "MY_BRAIN_TOKEN"
name = "laptop"                 # optional: sent as client.machine
# turn_timeout_secs = 190       # give up on a turn after this (default 190 s)
# fallback = "openai"           # if the agent does not answer hello at start
# stt = "local"                 # "local" or "openai" (default follows the brain)
# tts = "local"
```

Try it with the example brain (Python, standard library only), which says back
what you said:

```bash
python examples/echo_brain.py          # http://127.0.0.1:8765, token "dev"
echo dev > /tmp/token                  # and token_file = "/tmp/token" above
cargo run --release -- --brain http --ptt-key scroll-lock
```

`replay-wav <file.wav>` runs a recording through the whole pipeline
(transcribe, one turn, speech written to `replay-out/NN.wav`) and prints how
long each step took from key-up. It marks the turn as a scripted test
(`client.name` is `quick-assistant-probe`), so your agent can tell it from a
person, and it does not run local tools unless you pass `--run-tools`.

### Local speech

- **Listening: whisper.cpp** (through `whisper-rs`, built in by the default
  `local-stt` feature; it needs `cmake` and `clang` to build). The default
  model, `ggml-base.en.bin` (148 MB), downloads itself into
  `<cache dir>/quick-assistant/models/` on first use, or set `whisper_model`.
  It is loaded and warmed once at start. NVIDIA GPU: build with
  `--features cuda` (needs the CUDA toolkit).
- **Speaking: [Piper](https://github.com/rhasspy/piper)**, a neural voice that
  runs on the CPU many times faster than real time. One Piper process stays
  running with the voice loaded. Download a Piper release and a voice (the
  default is `en_US-lessac-medium.onnx` plus its `.onnx.json`, from
  [piper-voices](https://huggingface.co/rhasspy/piper-voices)), and set
  `piper_bin` and `piper_voice`, or put `piper` on your PATH and the voice in
  the models folder.
- OpenAI's Whisper and TTS stay available: `stt = "openai"`, `tts = "openai"`
  (or `--stt` / `--tts`), with `OPENAI_API_KEY` set.

## Plug in your own brain: the contract

This is everything an agent has to serve for Quick Assistant to use it as its
brain. A new version of the contract gets a new number in `hello`.

#### Config (on the client's machine, never in the repo)
- `brain = "openai" | "http"`. `openai` is today's v1 behaviour, kept working.
- For `http`: `url` (base URL) and a token read from a local file or env var named in the config.
- `name` (optional): a label this client sends as `client.machine`, for example `laptop`. The client never
  derives it from the hostname by default.

#### Endpoints
All requests carry `Authorization: Bearer <token>`. JSON bodies are UTF-8.

- `GET /v1/hello` returns `{"name": "<brain's name>", "contract": 1, "tools": true|false}`. The client calls it
  at start and says one line if it fails, then keeps running on its configured fallback, if any (say which).
- `POST /v1/turn` with
  `{"session": "<id for this push-to-talk process>", "text": "<what he said>", "spoken": true,
    "client": {"name": "quick-assistant", "version": "<v>", "machine": "<config name>"},
    "tools": [{"name": "...", "description": "...", "parameters": {<JSON schema>}}]}`
  returns `text/event-stream` with these events, in order:
  - `delta` `{"text": "..."}`: speakable text. The client speaks it as it streams, sentence by sentence.
  - `tool_call` `{"id": "...", "name": "...", "arguments": {...}}`: the client runs that local tool (only one it
    listed in `tools`), then `POST /v1/tool_result` with `{"session", "id", "output": "<text>"}` or
    `{"session", "id", "error": "<text>"}`. The stream stays open and continues.
  - `done` `{"text": "<the whole reply>"}`: the turn ended.
  - `error` `{"message": "..."}`: the turn failed. The client speaks one short line saying so.
- `POST /v1/cancel` `{"session"}`: the key was pressed during speech. The client stops speaking at once, on its
  own, whether or not the brain answers this; a brain MAY stop its work.

#### Rules both sides keep
- An early `delta` such as "On it." is allowed only when it is true. Never a made-up answer.
- A tool runs only on the machine the client is on, only while that turn's stream is open, and only from the
  list that client sent.
- The client gives up on a turn after a bound it states (say the number), speaks one line, and keeps working.
- Interrupt by key press always works, and ducking stays.

#### What this client does, concretely
- It offers its local tools (volume, media keys, open an app, clipboard,
  timers, stopwatch, system info and more: the list in `src/tools.rs`) as
  `tools` on every turn, and runs a `tool_call` only for a tool it offered.
- Timers going off and tools that report later arrive as their own turn with
  `"spoken": false`.
- It gives up on a turn after `turn_timeout_secs` (**190 s** by default), says
  "No answer from <brain> in 190 seconds.", posts `/v1/cancel`, and keeps
  listening.
- Pressing the key while it is answering stops the voice at once and posts
  `/v1/cancel`; the next turn starts clean.

## Setup

> **Note**: Run the setup script first to install system dependencies.
>
> ```bash
> ./setup.sh
> ```

## Usage

Start the assistant with cargo:

```bash
cargo run --release
```

Use `--help` for more options.
