//! Local test transport for the real desktop process, including tray-only runs.
//! Active only when test mode is enabled with an isolated profile.

use crate::{app::after_call, After, Shell};
use gleanash::control::{self, Event};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::sync::{mpsc::Receiver, Arc};

fn emit(value: &Value) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "@{value}");
    let _ = out.flush();
}

/// The commands only the app can answer (they need the tray icon or the window; a tray-only run has no page to ask the shell
/// with): `test_balloon_click`, what Windows sends when the person clicks a tray notification; on the Mac the window's
/// close and open, the login question, and a script or a picture of the page. `hook(cmd, request)` answers them, `None` for
/// every other command.
pub(crate) fn start(shell: Arc<Shell>, events: Receiver<Event>, hook: impl Fn(&str, &Value) -> Option<Value> + Send + 'static) {
    emit(&json!({"v": control::VERSION, "ev": "control"}));
    std::thread::spawn(move || {
        for event in events {
            emit(&control::event_json(&event));
        }
    });
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let (answer, after) = match serde_json::from_str::<Value>(&line) {
                // `"async": true`: this request runs on a thread of its own and its answer comes when it ends,
                // so a long job (an import) does not hold the next line (tests that ask for the update while one runs).
                Ok(request) if request.get("async").and_then(Value::as_bool) == Some(true) => {
                    let shell = shell.clone();
                    std::thread::spawn(move || {
                        let (answer, after) = shell.dispatch(request);
                        emit(&answer);
                        after_call(after);
                    });
                    continue;
                }
                Ok(request) => match request.get("cmd").and_then(Value::as_str).and_then(|cmd| hook(cmd, &request)) {
                    Some(answer) => (control::answer(request.get("id").unwrap_or(&Value::Null), Ok(answer)), After::Nothing),
                    None => shell.dispatch(request),
                },
                Err(e) => (
                    control::answer(
                        &Value::Null,
                        Err(control::Error::new("bad_request", e.to_string())),
                    ),
                    After::Nothing,
                ),
            };
            emit(&answer);
            after_call(after);
            if after == After::Quit {
                break;
            }
        }
    });
}
