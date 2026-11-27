//! The local tools this client offers a brain: ONE list, read by every brain.
//!
//! The `openai` brain sends these as chat-completion functions; the `http`
//! brain sends them as the contract's `tools` (name, description, JSON schema).
//! Adding a tool here offers it to both; `call_fn` in main.rs runs it.

use serde_json::{json, Value};

/// One local tool, as a brain sees it.
#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    /// The arguments as a JSON schema object.
    pub parameters: Value,
}

impl ToolSpec {
    /// The contract's shape: `{"name", "description", "parameters"}`.
    pub fn to_contract_json(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "parameters": self.parameters,
        })
    }
}

/// Whether `name` is one of the tools in [`all`].
pub fn is_offered(name: &str) -> bool {
    all().iter().any(|t| t.name == name)
}

/// Every local tool, in the order they are offered.
pub fn all() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "set_screen_brightness",
            description: "Sets the brightness of the device's screen.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "brightness": {
                        "type": "string",
                        "description": "The brightness of the screen. A number between 0 and 100.",
                    },
                },
                "required": ["brightness"],
            }),
        },
        ToolSpec {
            name: "media_controls",
            description: "Plays/Pauses/Seeks media.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "media_button": { "type": "string", "enum": ["MediaStop", "MediaNextTrack", "MediaPlayPause", "MediaPrevTrack", "VolumeUp", "VolumeDown", "VolumeMute"] },
                },
                "required": ["media_button"],
            }),
        },
        ToolSpec {
            name: "set_volume",
            description: "Sets the system volume on Windows to a value between 0 and 100.",
            parameters: json!({
                "type": "object",
                "properties": { "volume": { "type": "integer" } },
                "required": ["volume"],
            }),
        },
        ToolSpec {
            name: "open_application",
            description: "naively opens an application by pressing the super key to open system search and then types the name of the application and presses enter.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "application": { "type": "string" },
                },
                "required": ["application"],
            }),
        },
        ToolSpec {
            name: "open_logs_folder",
            description: "Opens this program's logging folder in the default file browser for the user to see.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "open_openai_billing",
            description: "Opens the OpenAI usage dashboard in the default web browser.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "open_assistance_repo",
            description: "Opens the AI Assistance repository in the default web browser.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "sysinfo",
            description: "Returns this system's information.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "get_system_processes",
            description: "Returns this system's processes with their pid, name, start_time, runtime, status, cpu_usage, exe_path and other information.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "kill_processes_with_name",
            description: "Kills all processes with a given name. ALWAYS call \"get_system_processes\" first to get the name of the process you want to kill.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "process_name": { "type": "string" },
                },
                "required": ["process_name"],
            }),
        },
        ToolSpec {
            name: "speedtest",
            description: "Runs an internet speedtest and returns the results.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "set_timer_at",
            description: "Sets a timer to go off at a specific time. Pass the time as rfc3339 datetime string. Example: \"2024-12-04T00:44:00-08:00\". The description field is optional, add descriptions that will tell you what to remind the user to do, if anything, after the timer goes off.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "time": { "type": "string" },
                    "description": { "type": "string" },
                },
                "required": ["time"],
            }),
        },
        ToolSpec {
            name: "check_on_timers",
            description: "Displays all timers that are currently set. The time they are set to go off and the duration remaining until they go off.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "delete_timer_by_id",
            description: "Deletes a timer by it's ID. Pass the ID of the timer you want to delete. To get the ID of a timer, call the \"check_on_timers\" function.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "timer_id": { "type": "integer" },
                },
                "required": ["timer_id"],
            }),
        },
        ToolSpec {
            name: "show_live_log_stream",
            description: "Shows live updates of the log file via opening powershell and running 'Get-Content -Path \"path/to/log/file\" -Wait'.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "set_clipboard",
            description: "Sets the clipboard to the given text.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "clipboard_text": { "type": "string" },
                },
                "required": ["clipboard_text"],
            }),
        },
        ToolSpec {
            name: "get_clipboard",
            description: "Returns the current clipboard text.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "qr_to_clipboard",
            description: "Copies a QR code image for the given text to the clipboard.",
            parameters: json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"],
            }),
        },
        ToolSpec {
            name: "set_speech_speed",
            description: "Sets how fast the AI voice speaks. Speed must be between 0.5 and 100.0.",
            parameters: json!({
                "type": "object",
                "properties": { "speed": { "type": "number" } },
                "required": ["speed"],
            }),
        },
        ToolSpec {
            name: "get_speech_speed",
            description: "Returns the current AI voice speech speed.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "mute_speech",
            description: "Mutes the AI voice so no speech is played.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "unmute_speech",
            description: "Unmutes the AI voice so responses are spoken again.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "set_voice",
            description: "Changes the AI speaking voice. Pass one of: alloy, ash, coral, echo, fable, onyx, nova, sage, shimmer.",
            parameters: json!({
                "type": "object",
                "properties": { "voice": { "type": "string" } },
                "required": ["voice"],
            }),
        },
        ToolSpec {
            name: "get_voice",
            description: "Returns the name of the current AI voice.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "get_location",
            description: "Returns an approximate location based on the machine's IP address.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "list_output_devices",
            description: "Lists available audio output devices. The default device is marked with '(Default)'.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "set_output_device",
            description: "Sets the audio output device by name. Pass 'Default Audio Output Device' to use the system default.",
            parameters: json!({
                "type": "object",
                "properties": { "device_name": { "type": "string" } },
                "required": ["device_name"],
            }),
        },
        ToolSpec {
            name: "start_stopwatch",
            description: "Starts the stopwatch. If already running, does nothing. If paused, resumes from where it left off.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "stop_stopwatch",
            description: "Stops (pauses) the stopwatch and returns the total elapsed time. Can be resumed later with start_stopwatch.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "check_stopwatch",
            description: "Returns the current elapsed time on the stopwatch without stopping it. Shows whether it's running or stopped.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "reset_stopwatch",
            description: "Resets the stopwatch to zero and stops it if it's running.",
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": [],
            }),
        },
        ToolSpec {
            name: "paste_clipboard_in_chunks",
            description: "Takes the current clipboard contents, splits it into chunks of a specified character size, and pastes each chunk by emulating Ctrl+V followed by Enter. This sends each chunk as a separate message. Supports optional Discord markdown formatting: 'quote' adds '> ' prefix to each line, 'code' or 'codeblock' wraps in triple backticks (```). Use 'normal' or omit for no formatting.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "chunk_size": {
                        "type": "integer",
                        "description": "The maximum number of characters per chunk. Must be greater than 0.",
                    },
                    "format": {
                        "type": "string",
                        "enum": ["normal", "quote", "code", "codeblock"],
                        "description": "Optional formatting style. 'quote' adds '> ' to each line for Discord quotes. 'code' or 'codeblock' wraps text in triple backticks for code blocks. 'normal' (default) pastes without formatting.",
                    },
                },
                "required": ["chunk_size"],
            }),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn tool_names_are_unique() {
        let tools = all();
        let names: HashSet<_> = tools.iter().map(|t| t.name).collect();
        assert_eq!(names.len(), tools.len());
    }

    #[test]
    fn every_tool_takes_an_object_schema() {
        for tool in all() {
            assert_eq!(tool.parameters["type"], "object", "{}", tool.name);
            assert!(tool.parameters["properties"].is_object(), "{}", tool.name);
            for required in tool.parameters["required"].as_array().unwrap() {
                let field = required.as_str().unwrap();
                assert!(
                    tool.parameters["properties"].get(field).is_some(),
                    "{} requires {} but does not define it",
                    tool.name,
                    field
                );
            }
        }
    }

    #[test]
    fn the_contract_shape_carries_name_description_and_schema() {
        let tool = all().into_iter().find(|t| t.name == "set_volume").unwrap();
        let json = tool.to_contract_json();
        assert_eq!(json["name"], "set_volume");
        assert!(json["description"].as_str().unwrap().contains("volume"));
        assert_eq!(json["parameters"]["required"][0], "volume");
        assert!(is_offered("set_volume"));
        assert!(!is_offered("format_hard_drive"));
    }
}
