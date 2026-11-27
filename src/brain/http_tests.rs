//! The `http` brain against an in-process mock of the contract: streaming,
//! the tool round trip, errors, cancel on key press, and the turn bound.

use super::*;
use std::io::{BufRead, BufReader, Read};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

/// One request the mock received.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    auth: String,
    body: Value,
}

/// What the mock does for `POST /v1/turn`, step by step.
#[derive(Clone)]
enum Step {
    Event(&'static str, Value),
    /// Wait (up to 3 s) for the tool result with this id, then stream its
    /// output (or error) back as a delta.
    EchoToolResult(&'static str),
    Sleep(u64),
}

struct Mock {
    url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Mock {
    fn start(turn: Vec<Step>) -> Mock {
        Self::start_with_status(turn, 200)
    }

    fn start_with_status(turn: Vec<Step>, turn_status: u16) -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let thread_seen = seen.clone();
        thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { continue };
                let seen = thread_seen.clone();
                let turn = turn.clone();
                thread::spawn(move || serve(conn, seen, turn, turn_status));
            }
        });
        Mock { url, seen }
    }

    fn seen(&self, path: &str) -> Vec<Seen> {
        self.seen.lock().unwrap().iter().filter(|s| s.path == path).cloned().collect()
    }

    /// Waits up to `ms` for a request to `path`.
    fn wait_for(&self, path: &str, ms: u64) -> Vec<Seen> {
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until {
            let got = self.seen(path);
            if !got.is_empty() {
                return got;
            }
            thread::sleep(Duration::from_millis(10));
        }
        Vec::new()
    }
}

fn serve(mut conn: TcpStream, seen: Arc<Mutex<Vec<Seen>>>, turn: Vec<Step>, turn_status: u16) {
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let (mut length, mut auth) = (0usize, String::new());
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (k, v) = line.split_once(':').unwrap();
        match k.to_ascii_lowercase().as_str() {
            "content-length" => length = v.trim().parse().unwrap(),
            "authorization" => auth = v.trim().to_string(),
            _ => {}
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    seen.lock().unwrap().push(Seen { method, path: path.clone(), auth: auth.clone(), body });

    if auth != "Bearer test-token" {
        let _ = conn.write_all(
            b"HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"error\":\"no\"}\n",
        );
        return;
    }
    match path.as_str() {
        "/v1/hello" => {
            let body = r#"{"name":"mock brain","contract":1,"tools":true}"#;
            let _ = write!(
                conn,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
        "/v1/turn" if turn_status != 200 => {
            let _ = write!(
                conn,
                "HTTP/1.1 {turn_status} Nope\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope"
            );
        }
        "/v1/turn" => {
            let _ = conn.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
            );
            for step in turn {
                match step {
                    Step::Event(name, data) => {
                        if write!(conn, "event: {name}\ndata: {data}\n\n").is_err() {
                            return;
                        }
                    }
                    Step::Sleep(ms) => thread::sleep(Duration::from_millis(ms)),
                    Step::EchoToolResult(id) => {
                        let until = Instant::now() + Duration::from_secs(3);
                        let result = loop {
                            let hit = seen
                                .lock()
                                .unwrap()
                                .iter()
                                .find(|s| s.path == "/v1/tool_result" && s.body["id"] == id)
                                .cloned();
                            if let Some(hit) = hit {
                                break Some(hit.body);
                            }
                            if Instant::now() > until {
                                break None;
                            }
                            thread::sleep(Duration::from_millis(10));
                        };
                        let text = match result {
                            Some(b) if b["output"].is_string() => format!("tool said {}.", b["output"].as_str().unwrap()),
                            Some(b) => format!("tool failed {}.", b["error"].as_str().unwrap_or("?")),
                            None => "no tool result ever came.".to_string(),
                        };
                        let _ = write!(conn, "event: delta\ndata: {}\n\n", json!({ "text": text }));
                    }
                }
                let _ = conn.flush();
            }
        }
        _ => {
            let _ = conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        }
    }
}

/// A TurnIo that records what the brain did with it.
#[derive(Default)]
struct Watch {
    said: Vec<(Instant, String)>,
    tools: Vec<(String, String)>,
    failures: Vec<String>,
    stop: Arc<AtomicBool>,
    stop_after_first_say: bool,
}

impl Watch {
    fn text(&self) -> String {
        self.said.iter().map(|(_, t)| t.as_str()).collect()
    }
}

impl TurnIo for Watch {
    fn say(&mut self, text: &str) {
        self.said.push((Instant::now(), text.to_string()));
        if self.stop_after_first_say {
            self.stop.store(true, Ordering::SeqCst);
        }
    }
    fn new_reply(&mut self) {}
    fn end_sentence(&mut self) {
        self.said.push((Instant::now(), "|".to_string()));
    }
    fn call_tool(&mut self, name: &str, args: &str) -> Option<String> {
        self.tools.push((name.to_string(), args.to_string()));
        Some(format!("{name} ran"))
    }
    fn should_stop(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
    fn fail_with_sound(&mut self, line: &str) {
        self.failures.push(line.to_string());
    }
    fn fail_out_loud(&mut self, line: &str) {
        self.failures.push(line.to_string());
    }
}

fn brain(mock: &Mock, timeout_ms: u64) -> HttpBrain {
    HttpBrain::new(HttpConfig {
        url: mock.url.clone(),
        token: "test-token".into(),
        machine: Some("test-box".into()),
        turn_timeout: Duration::from_millis(timeout_ms),
    })
}

fn say(text: &str) -> Message {
    Message::User { content: text.into() }
}

#[test]
fn hello_names_the_brain_and_a_wrong_token_is_refused() {
    let mock = Mock::start(vec![]);
    let mut b = brain(&mock, 5_000);
    let hello = b.hello().unwrap();
    assert_eq!(hello, Hello { name: "mock brain".into(), contract: 1, tools: true });
    assert!(b.describe().contains("mock brain"), "{}", b.describe());

    let mut wrong = HttpBrain::new(HttpConfig { token: "nope".into(), ..b.cfg.clone() });
    let err = wrong.hello().unwrap_err().to_string();
    assert!(err.contains("401"), "{err}");
    assert!(wrong.describe().contains("did not answer hello"));
}

#[test]
fn deltas_are_spoken_as_they_stream_not_after_done() {
    let mock = Mock::start(vec![
        Step::Event("delta", json!({"text": "Hello there. "})),
        Step::Sleep(400),
        Step::Event("delta", json!({"text": "Second sentence."})),
        Step::Event("done", json!({"text": "Hello there. Second sentence."})),
    ]);
    let mut b = brain(&mock, 5_000);
    let mut io = Watch::default();
    b.turn(say("hi"), &mut io);

    assert_eq!(io.text(), "Hello there. | Second sentence.|");
    assert!(io.failures.is_empty(), "{:?}", io.failures);
    let gap = io.said[2].0 - io.said[1].0;
    assert!(gap >= Duration::from_millis(300), "the first delta waited for the second: {gap:?}");

    let turn = &mock.seen("/v1/turn")[0];
    assert_eq!(turn.method, "POST");
    assert_eq!(turn.auth, "Bearer test-token");
    assert_eq!(turn.body["text"], "hi");
    assert_eq!(turn.body["spoken"], true);
    assert_eq!(turn.body["session"], b.session());
    assert_eq!(turn.body["client"]["name"], CLIENT_NAME);
    assert_eq!(turn.body["client"]["machine"], "test-box");
    assert_eq!(turn.body["tools"].as_array().unwrap().len(), tools::all().len());
}

#[test]
fn an_early_ack_is_spoken_at_once_and_spaced_from_the_answer() {
    let mock = Mock::start(vec![
        Step::Event("delta", json!({"text": "On it."})),
        Step::Sleep(400),
        Step::Event("delta", json!({"text": "The answer"})),
        Step::Event("delta", json!({"text": " is here."})),
        Step::Event("done", json!({"text": "..."})),
    ]);
    let mut b = brain(&mock, 5_000);
    let mut io = Watch::default();
    b.turn(say("hi"), &mut io);
    // The ack's sentence ends (|) before the answer arrives, and they read apart.
    assert_eq!(io.text(), "On it.| The answer is here.|");
    let ack_spoken = io.said[1].0;
    let answer = io.said[2].0;
    assert!(answer - ack_spoken >= Duration::from_millis(300), "the ack waited for the answer");
}

#[test]
fn a_timer_or_tool_report_is_sent_as_not_spoken() {
    let mock = Mock::start(vec![Step::Event("done", json!({"text": ""}))]);
    let mut b = brain(&mock, 5_000);
    b.turn(
        Message::Function { fn_name: "check_on_timers".into(), content: "A timer went off".into() },
        &mut Watch::default(),
    );
    let turn = &mock.seen("/v1/turn")[0];
    assert_eq!(turn.body["spoken"], false);
    assert_eq!(turn.body["text"], "[check_on_timers] A timer went off");
}

#[test]
fn a_tool_call_runs_locally_and_its_result_goes_back_on_the_open_turn() {
    let mock = Mock::start(vec![
        Step::Event("delta", json!({"text": "Setting it. "})),
        Step::Event("tool_call", json!({"id": "t1", "name": "set_volume", "arguments": {"volume": 30}})),
        Step::EchoToolResult("t1"),
        Step::Event("done", json!({"text": "..."})),
    ]);
    let mut b = brain(&mock, 5_000);
    let mut io = Watch::default();
    b.turn(say("volume thirty"), &mut io);

    assert_eq!(io.tools, vec![("set_volume".to_string(), r#"{"volume":30}"#.to_string())]);
    assert_eq!(io.text(), "Setting it. | tool said set_volume ran.|");
    let result = &mock.seen("/v1/tool_result")[0];
    assert_eq!(result.auth, "Bearer test-token");
    assert_eq!(result.body, json!({"session": b.session(), "id": "t1", "output": "set_volume ran"}));
}

#[test]
fn a_tool_the_client_did_not_offer_is_refused_and_never_run() {
    let mock = Mock::start(vec![
        Step::Event("tool_call", json!({"id": "t9", "name": "format_disk", "arguments": {}})),
        Step::EchoToolResult("t9"),
        Step::Event("done", json!({"text": ""})),
    ]);
    let mut b = brain(&mock, 5_000);
    let mut io = Watch::default();
    b.turn(say("do it"), &mut io);

    assert!(io.tools.is_empty(), "{:?}", io.tools);
    assert_eq!(io.text(), "tool failed format_disk is not a tool this client offered.|");
}

#[test]
fn an_error_event_is_said_in_one_line_and_ends_the_turn() {
    let mock = Mock::start(vec![
        Step::Event("error", json!({"message": "the agent is asleep"})),
        Step::Event("delta", json!({"text": "never spoken"})),
    ]);
    let mut b = brain(&mock, 5_000);
    let mut io = Watch::default();
    b.turn(say("hi"), &mut io);

    assert!(io.said.is_empty());
    assert_eq!(io.failures.len(), 1);
    assert!(io.failures[0].contains("the agent is asleep"), "{:?}", io.failures);
}

#[test]
fn a_refused_turn_is_said_with_its_status() {
    let mock = Mock::start_with_status(vec![], 503);
    let mut b = brain(&mock, 5_000);
    let mut io = Watch::default();
    b.turn(say("hi"), &mut io);
    assert_eq!(io.failures.len(), 1);
    assert!(io.failures[0].contains("503"), "{:?}", io.failures);
}

#[test]
fn a_stream_that_ends_without_done_is_a_failure_not_silence() {
    let mock = Mock::start(vec![Step::Event("delta", json!({"text": "Half "}))]);
    let mut b = brain(&mock, 5_000);
    let mut io = Watch::default();
    b.turn(say("hi"), &mut io);
    assert_eq!(io.text(), "Half ");
    assert!(io.failures[0].contains("cut off"), "{:?}", io.failures);
}

#[test]
fn the_key_press_stops_the_turn_at_once_and_tells_the_brain() {
    let mock = Mock::start(vec![
        Step::Event("delta", json!({"text": "A long answer. "})),
        Step::Sleep(10_000),
        Step::Event("delta", json!({"text": "never heard"})),
    ]);
    let mut b = brain(&mock, 30_000);
    let mut io = Watch { stop_after_first_say: true, ..Default::default() };
    let started = Instant::now();
    b.turn(say("hi"), &mut io);
    let took = started.elapsed();

    assert!(took < Duration::from_millis(1_500), "stopping took {took:?}");
    assert_eq!(io.text(), "A long answer. ");
    assert!(io.failures.is_empty(), "a stop is not a failure: {:?}", io.failures);
    let cancel = mock.wait_for("/v1/cancel", 2_000);
    assert_eq!(cancel.len(), 1, "the brain was never told");
    assert_eq!(cancel[0].body, json!({"session": b.session()}));
}

#[test]
fn a_key_press_while_the_brain_is_silent_also_stops() {
    let mock = Mock::start(vec![Step::Sleep(10_000)]);
    let mut b = brain(&mock, 30_000);
    let mut io = Watch::default();
    let stop = io.stop.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        stop.store(true, Ordering::SeqCst);
    });
    let started = Instant::now();
    b.turn(say("hi"), &mut io);
    assert!(started.elapsed() < Duration::from_millis(1_500), "{:?}", started.elapsed());
    assert_eq!(mock.wait_for("/v1/cancel", 2_000).len(), 1);
}

#[test]
fn a_silent_brain_is_given_up_on_at_the_stated_bound() {
    let mock = Mock::start(vec![Step::Sleep(10_000)]);
    let mut b = brain(&mock, 700);
    let mut io = Watch::default();
    let started = Instant::now();
    b.turn(say("hi"), &mut io);
    let took = started.elapsed();

    assert!(took >= Duration::from_millis(700) && took < Duration::from_millis(1_500), "{took:?}");
    assert_eq!(io.failures.len(), 1);
    assert!(io.failures[0].starts_with("No answer from"), "{:?}", io.failures);
    assert_eq!(mock.wait_for("/v1/cancel", 2_000).len(), 1);
}

#[test]
fn the_default_turn_bound_is_stated() {
    assert_eq!(crate::config::DEFAULT_TURN_TIMEOUT_SECS, 190);
}

#[test]
fn a_probe_says_it_is_a_probe() {
    let mock = Mock::start(vec![Step::Event("done", json!({"text": ""}))]);
    let mut b = brain(&mock, 5_000).into_probe();
    b.turn(say("test"), &mut Watch::default());
    assert_eq!(mock.seen("/v1/turn")[0].body["client"]["name"], PROBE_CLIENT_NAME);
}

#[test]
fn sse_events_survive_any_chunking() {
    let body = b"event: delta\r\ndata: {\"text\":\"a\"}\r\n\r\n: keep-alive\n\nevent: done\ndata: {\"text\":\"a\"}\n\n";
    for split in 1..body.len() {
        let mut p = SseParser::new();
        let mut events = p.feed(&body[..split]);
        events.extend(p.feed(&body[split..]));
        assert_eq!(
            events,
            vec![
                SseEvent { event: "delta".into(), data: r#"{"text":"a"}"#.into() },
                SseEvent { event: "done".into(), data: r#"{"text":"a"}"#.into() },
            ],
            "split at {split}"
        );
    }
}

#[test]
fn sse_multi_line_data_is_joined() {
    let mut p = SseParser::new();
    let events = p.feed(b"data: one\ndata: two\n\n");
    assert_eq!(events, vec![SseEvent { event: "message".into(), data: "one\ntwo".into() }]);
}
