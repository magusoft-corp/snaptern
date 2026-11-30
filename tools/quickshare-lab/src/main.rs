//! Quick Share lab: guided test scenarios for Snaptern's Quick Share support. Serves a
//! page on http://127.0.0.1:7878 that walks the tester through each scenario and records
//! Bluetooth beacons, mDNS traffic, protocol frames and the outcome into
//! `~/.local/share/snaptern-qs-lab/<session>/`.

mod announce;
mod ble;
mod dns;
mod env;
mod events;
mod png;
mod run;
mod scenarios;
mod tui;

use events::rec;
use run::{Run, Setup};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("ui.html");

struct Lab {
    session: PathBuf,
    setup: Setup,
    /// Scenario ID → attempts (summary + answers).
    attempts: Vec<Value>,
    running: Option<Run>,
}

impl Lab {
    fn start(&mut self, id: &str) -> Result<(), String> {
        if self.running.is_some() {
            return Err("another scenario is running".into());
        }
        let sc = scenarios::find(id).ok_or("unknown scenario")?;
        let n = self.attempts.iter().filter(|a| a["id"] == sc.id).count() as u32 + 1;
        match Run::start(sc, n, &self.session, &self.setup) {
            Ok(r) => {
                self.running = Some(r);
                Ok(())
            }
            Err(e) => {
                ev!("lab", "error", "could not start {}: {e}", sc.id);
                rec().end();
                Err(e)
            }
        }
    }

    fn stop(&mut self) -> Result<Value, String> {
        let r = self.running.take().ok_or("nothing is running")?;
        let (id, attempt, dir) = (r.scenario.id, r.attempt, r.dir.clone());
        let summary = r.stop(&self.setup);
        self.attempts.push(json!({
            "id": id, "attempt": attempt, "dir": dir,
            "outcome": summary["milestones"]["outcome"], "answers": Value::Null,
        }));
        self.save();
        Ok(summary)
    }

    fn answer(&mut self, id: &str, attempt: u32, answers: Value) -> bool {
        let mut found = false;
        for a in self.attempts.iter_mut() {
            if a["id"] == id && a["attempt"] == attempt {
                a["answers"] = answers.clone();
                if let Some(dir) = a["dir"].as_str() {
                    let _ = std::fs::write(
                        PathBuf::from(dir).join("answers.json"),
                        serde_json::to_vec_pretty(&answers).unwrap_or_default(),
                    );
                }
                found = true;
            }
        }
        self.save();
        found
    }

    fn save(&self) {
        let state = json!({"setup": self.setup, "attempts": self.attempts});
        let _ = std::fs::write(
            self.session.join("session.json"),
            serde_json::to_vec_pretty(&state).unwrap_or_default(),
        );
    }
}

fn stamp() -> String {
    let secs = events::now_ms() / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn open_session(new: bool) -> Lab {
    let root = env::data_dir().join("sessions");
    let _ = std::fs::create_dir_all(&root);
    let latest = std::fs::read_dir(&root)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("session.json").exists())
        .max();
    if !new && let Some(dir) = latest {
        let state: Value = std::fs::read(dir.join("session.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Value::Null);
        return Lab {
            setup: serde_json::from_value(state["setup"].clone()).unwrap_or_default(),
            attempts: state["attempts"].as_array().cloned().unwrap_or_default(),
            session: dir,
            running: None,
        };
    }
    let session = root.join(stamp());
    let _ = std::fs::create_dir_all(&session);
    {
        let path = session.join("environment.json");
        std::thread::spawn(move || {
            let _ = std::fs::write(
                path,
                serde_json::to_vec_pretty(&env::snapshot()).unwrap_or_default(),
            );
        });
    }
    let lab = Lab {
        session,
        setup: Setup::default(),
        attempts: Vec::new(),
        running: None,
    };
    lab.save();
    lab
}

fn json_response(v: Value) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_data(serde_json::to_vec(&v).unwrap_or_default())
        .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
}

fn body(req: &mut Request) -> Value {
    let mut s = String::new();
    let _ = req.as_reader().read_to_string(&mut s);
    serde_json::from_str(&s).unwrap_or(Value::Null)
}

fn state(lab: &Lab) -> Value {
    json!({
        "session": lab.session,
        "setup": lab.setup,
        "scenarios": scenarios::ALL,
        "attempts": lab.attempts,
        "running": lab.running.as_ref().map(|r| json!({
            "id": r.scenario.id, "attempt": r.attempt, "device_name": r.device_name,
            "elapsed": r.elapsed(), "milestones": *r.ms.lock().unwrap(),
        })),
        "capture": env::capture_ready(),
        "net": env::net(),
        "rqs": run::rqs_driver().exists(),
        // The Snaptern app itself receiving would show up on the phone too.
        "app_receiving": std::net::TcpListener::bind(("0.0.0.0", snaptern_share::DEFAULT_PORT)).is_err(),
    })
}

fn handle(lab: &Mutex<Lab>, mut req: Request) {
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let method = req.method().clone();
    let resp = match (method, path) {
        (Method::Get, "/") => Response::from_string(PAGE)
            .with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap()),
        (Method::Get, "/api/state") => json_response(state(&lab.lock().unwrap())),
        (Method::Get, "/api/events") => {
            let since = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("since="))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let all = query.contains("all=1");
            json_response(json!(rec().since(since, all)))
        }
        (Method::Post, "/api/setup") => {
            let v = body(&mut req);
            let mut l = lab.lock().unwrap();
            if let Ok(s) = serde_json::from_value(v) {
                l.setup = s;
                l.save();
            }
            json_response(json!({"ok": true}))
        }
        (Method::Post, "/api/start") => {
            let v = body(&mut req);
            let r = lab.lock().unwrap().start(v["id"].as_str().unwrap_or(""));
            json_response(match r {
                Ok(()) => json!({"ok": true}),
                Err(e) => json!({"ok": false, "error": e}),
            })
        }
        (Method::Post, "/api/stop") => json_response(match lab.lock().unwrap().stop() {
            Ok(summary) => json!({"ok": true, "summary": summary}),
            Err(e) => json!({"ok": false, "error": e}),
        }),
        (Method::Post, "/api/answers") => {
            let v = body(&mut req);
            let ok = lab.lock().unwrap().answer(
                v["id"].as_str().unwrap_or(""),
                v["attempt"].as_u64().unwrap_or(0) as u32,
                v["answers"].clone(),
            );
            json_response(json!({"ok": ok}))
        }
        (Method::Post, "/api/capture") => json_response(match env::enable_capture() {
            Ok(()) => json!({"ok": true}),
            Err(e) => json!({"ok": false, "error": e}),
        }),
        (Method::Post, "/api/new-session") => {
            let mut l = lab.lock().unwrap();
            if l.running.is_some() {
                json_response(json!({"ok": false, "error": "stop the running scenario first"}))
            } else {
                let setup = l.setup.clone();
                *l = open_session(true);
                l.setup = setup;
                l.save();
                json_response(json!({"ok": true}))
            }
        }
        _ => Response::from_string("not found").with_status_code(404),
    };
    let _ = req.respond(resp);
}

fn main() {
    events::install_logger();
    let args: Vec<String> = std::env::args().collect();
    let port: u16 = args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse().ok())
        .unwrap_or(7878);
    let lab = Mutex::new(open_session(args.iter().any(|a| a == "--new")));
    let session = lab.lock().unwrap().session.clone();
    // The next free port when another lab is still running.
    let Some((server, port)) =
        (port..port + 20).find_map(|p| Server::http(("127.0.0.1", p)).ok().map(|s| (s, p)))
    else {
        eprintln!("can't listen on 127.0.0.1:{port}-{}", port + 19);
        std::process::exit(1);
    };
    let url = format!("http://127.0.0.1:{port}");
    let lab: &'static Mutex<Lab> = Box::leak(Box::new(lab));
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            std::thread::spawn(move || handle(lab, req));
        }
    });
    use std::io::IsTerminal;
    if args.iter().any(|a| a == "--web") || !std::io::stdout().is_terminal() {
        println!("Quick Share lab: {url}");
        println!("Recording into {}", session.display());
        loop {
            std::thread::park();
        }
    }
    if let Err(e) = tui::run(lab, url) {
        eprintln!("terminal interface failed: {e}");
    }
    snaptern_share::finish_goodbyes();
    println!("Recorded into {}", session.display());
}
