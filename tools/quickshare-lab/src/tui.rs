//! The lab in the terminal: pick a scenario, read what to do, start it, watch it live and
//! answer the questions, all with the keyboard.

use crate::events::{Event, rec};
use crate::scenarios::{self, Direction, Engine, Scenario};
use crate::{Lab, env, run};
use ratatui::crossterm::event::{
    self, Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::{DefaultTerminal, Frame};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

enum Mode {
    Browse,
    Running,
    Questions(Questions),
    Setup(SetupForm),
}

struct Questions {
    scenario: &'static Scenario,
    attempt: u32,
    outcome: String,
    index: usize,
    choice: usize,
    text: String,
    answers: serde_json::Map<String, Value>,
}

struct SetupForm {
    field: usize,
    values: [String; 5],
}

const SETUP_LABELS: [&str; 5] = [
    "Phone model (e.g. Galaxy S24)",
    "Android / One UI version",
    "Phone IP on Wi-Fi (optional: Settings > Wi-Fi > network details)",
    "Part of the phone's Quick Share name (used to pick it when sending)",
    "Notes (router, other devices nearby...)",
];

struct Status {
    at: Instant,
    capture: bool,
    rqs: bool,
    app_receiving: bool,
    net: String,
}

fn status() -> Status {
    let n = env::net();
    Status {
        at: Instant::now(),
        capture: env::capture_ready(),
        rqs: run::rqs_driver().exists(),
        app_receiving: std::net::TcpListener::bind(("0.0.0.0", snaptern_share::DEFAULT_PORT))
            .is_err(),
        net: format!(
            "{} {}",
            n.iface.unwrap_or_else(|| "no network".into()),
            n.ip.map(|i| i.to_string()).unwrap_or_default()
        ),
    }
}

struct App {
    lab: &'static Mutex<Lab>,
    url: String,
    mode: Mode,
    list: ListState,
    log: VecDeque<Event>,
    since: u64,
    debug: bool,
    message: Option<(String, Color)>,
    status: Status,
}

fn lock(lab: &Mutex<Lab>) -> std::sync::MutexGuard<'_, Lab> {
    lab.lock().unwrap_or_else(|e| e.into_inner())
}

fn attempts_of(lab: &Lab, id: &str) -> Vec<Value> {
    lab.attempts
        .iter()
        .filter(|a| a["id"] == id)
        .cloned()
        .collect()
}

fn verdict_color(a: &Value) -> Color {
    let phone = a["answers"]["phone_result"].as_str().unwrap_or("");
    let outcome = a["outcome"].as_str().unwrap_or("");
    if a["answers"].is_null() {
        Color::Yellow
    } else if outcome == "success" || phone.starts_with("Sent") || phone.starts_with("Received") {
        Color::Green
    } else if a["id"] == "E1" {
        Color::Cyan
    } else {
        Color::Red
    }
}

fn direction_text(d: Direction) -> &'static str {
    match d {
        Direction::Observe => "observe only",
        Direction::Receive => "phone → computer",
        Direction::Send => "computer → phone",
    }
}

pub fn run(lab: &'static Mutex<Lab>, url: String) -> std::io::Result<()> {
    let mut terminal = ratatui::init();
    let mut app = App {
        lab,
        url,
        mode: Mode::Browse,
        list: ListState::default().with_selected(Some(0)),
        log: VecDeque::new(),
        since: 0,
        debug: false,
        message: None,
        status: status(),
    };
    // Resume where the last session stopped: first scenario without an answered attempt.
    {
        let l = lock(lab);
        if let Some(i) = scenarios::ALL.iter().position(|s| {
            !l.attempts
                .iter()
                .any(|a| a["id"] == s.id && !a["answers"].is_null())
        }) {
            app.list.select(Some(i));
        }
        if l.setup.phone_model.is_empty() {
            app.message = Some((
                "Start with p: fill in the phone details.".into(),
                Color::Yellow,
            ));
        }
    }
    let result = loop_(&mut terminal, &mut app);
    ratatui::restore();
    result
}

fn loop_(terminal: &mut DefaultTerminal, app: &mut App) -> std::io::Result<()> {
    loop {
        if app.status.at.elapsed() > Duration::from_secs(3) {
            app.status = status();
        }
        pull_log(app);
        terminal.draw(|f| draw(f, app))?;
        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        let TermEvent::Key(mut key) = event::read()? else {
            continue;
        };
        // Some terminals send Enter as Ctrl+J / Ctrl+M.
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('j' | 'm'))
        {
            key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code != KeyCode::Char('c') {
            continue;
        }
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            stop_running(app);
            return Ok(());
        }
        if handle_key(terminal, app, key)? {
            stop_running(app);
            return Ok(());
        }
    }
}

fn pull_log(app: &mut App) {
    for e in rec().since(app.since, app.debug) {
        app.since = e.seq;
        if app.log.len() > 1500 {
            app.log.pop_front();
        }
        app.log.push_back(e);
    }
}

fn stop_running(app: &mut App) {
    let mut l = lock(app.lab);
    if l.running.is_some() {
        let _ = l.stop();
    }
}

fn selected(app: &App) -> &'static Scenario {
    &scenarios::ALL[app
        .list
        .selected()
        .unwrap_or(0)
        .min(scenarios::ALL.len() - 1)]
}

/// Returns true to quit.
fn handle_key(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    key: KeyEvent,
) -> std::io::Result<bool> {
    match &mut app.mode {
        Mode::Browse => match key.code {
            KeyCode::Char('q') | KeyCode::Esc => return Ok(true),
            KeyCode::Up | KeyCode::Char('k') => app.list.select_previous(),
            KeyCode::Down | KeyCode::Char('j') => app.list.select_next(),
            KeyCode::Char('p') => {
                let s = lock(app.lab).setup.clone();
                app.mode = Mode::Setup(SetupForm {
                    field: 0,
                    values: [s.phone_model, s.android, s.phone_ip, s.phone_name, s.notes],
                });
            }
            KeyCode::Char('w') => {
                let _ = std::process::Command::new("xdg-open")
                    .arg(&app.url)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                app.message = Some((format!("Opened {} in the browser.", app.url), Color::Green));
            }
            KeyCode::Char('c') => enable_capture(terminal, app)?,
            KeyCode::Char('a') => {
                let sc = selected(app);
                let pending = attempts_of(&lock(app.lab), sc.id)
                    .into_iter()
                    .rev()
                    .find(|a| a["answers"].is_null());
                match pending {
                    Some(a) => open_questions(app, sc, &a),
                    None => {
                        app.message = Some((
                            "No unanswered attempt for this scenario.".into(),
                            Color::Yellow,
                        ))
                    }
                }
            }
            KeyCode::Enter | KeyCode::Char('s') => {
                let sc = selected(app);
                let r = lock(app.lab).start(sc.id);
                match r {
                    Ok(()) => {
                        app.log.clear();
                        app.since = 0;
                        app.message = None;
                        app.mode = Mode::Running;
                    }
                    Err(e) => app.message = Some((format!("Could not start: {e}"), Color::Red)),
                }
            }
            _ => {}
        },
        Mode::Running => match key.code {
            KeyCode::Char('s') | KeyCode::Enter | KeyCode::Esc => {
                let sc = selected(app);
                let r = lock(app.lab).stop();
                match r {
                    Ok(summary) => {
                        let a = serde_json::json!({
                            "attempt": summary["attempt"],
                            "outcome": summary["milestones"]["outcome"],
                        });
                        open_questions(app, sc, &a);
                    }
                    Err(e) => {
                        app.message = Some((e, Color::Red));
                        app.mode = Mode::Browse;
                    }
                }
            }
            KeyCode::Char('d') => {
                app.debug = !app.debug;
            }
            _ => {}
        },
        Mode::Questions(q) => {
            let question = &q.scenario.questions[q.index];
            let free = question.options.is_empty();
            match key.code {
                KeyCode::Esc => {
                    app.message = Some((
                        "Answers postponed: select the scenario and press a.".into(),
                        Color::Yellow,
                    ));
                    app.mode = Mode::Browse;
                }
                KeyCode::Up if !free => q.choice = q.choice.saturating_sub(1),
                KeyCode::Down if !free => q.choice = (q.choice + 1).min(question.options.len() - 1),
                KeyCode::Char(c) if !free && c.is_ascii_digit() => {
                    let n = c.to_digit(10).unwrap_or(0) as usize;
                    if (1..=question.options.len()).contains(&n) {
                        q.choice = n - 1;
                    }
                }
                KeyCode::Char(c) if free => q.text.push(c),
                KeyCode::Backspace if free => {
                    q.text.pop();
                }
                KeyCode::Enter => {
                    let value = if free {
                        std::mem::take(&mut q.text)
                    } else {
                        question.options[q.choice].to_string()
                    };
                    q.answers.insert(question.id.into(), Value::String(value));
                    q.index += 1;
                    q.choice = 0;
                    if q.index == q.scenario.questions.len() {
                        let (id, attempt, answers) = (
                            q.scenario.id,
                            q.attempt,
                            Value::Object(std::mem::take(&mut q.answers)),
                        );
                        lock(app.lab).answer(id, attempt, answers);
                        let next = app.list.selected().unwrap_or(0) + 1;
                        if next < scenarios::ALL.len() {
                            app.list.select(Some(next));
                            app.message = Some((
                                format!(
                                    "Saved. Next up: {} - press Enter to start it (or ↑ to repeat {id}).",
                                    scenarios::ALL[next].id
                                ),
                                Color::Green,
                            ));
                        } else {
                            app.message = Some(("Saved. That was the last scenario - thank you! Tell Claude you are done.".into(), Color::Green));
                        }
                        app.mode = Mode::Browse;
                    }
                }
                _ => {}
            }
        }
        Mode::Setup(form) => match key.code {
            KeyCode::Esc => app.mode = Mode::Browse,
            KeyCode::Up | KeyCode::BackTab => form.field = form.field.saturating_sub(1),
            KeyCode::Down | KeyCode::Tab => form.field = (form.field + 1).min(4),
            KeyCode::Backspace => {
                form.values[form.field].pop();
            }
            KeyCode::Char(c) => form.values[form.field].push(c),
            KeyCode::Enter => {
                if form.field < 4 {
                    form.field += 1;
                } else {
                    let v = &form.values;
                    let mut l = lock(app.lab);
                    l.setup = run::Setup {
                        phone_model: v[0].trim().into(),
                        android: v[1].trim().into(),
                        phone_ip: v[2].trim().into(),
                        phone_name: v[3].trim().into(),
                        notes: v[4].trim().into(),
                    };
                    l.save();
                    drop(l);
                    app.message = Some(("Phone details saved.".into(), Color::Green));
                    app.mode = Mode::Browse;
                }
            }
            _ => {}
        },
    }
    Ok(false)
}

fn open_questions(app: &mut App, sc: &'static Scenario, attempt: &Value) {
    app.mode = Mode::Questions(Questions {
        scenario: sc,
        attempt: attempt["attempt"].as_u64().unwrap_or(1) as u32,
        outcome: attempt["outcome"].as_str().unwrap_or("").to_string(),
        index: 0,
        choice: 0,
        text: String::new(),
        answers: serde_json::Map::new(),
    });
}

fn enable_capture(terminal: &mut DefaultTerminal, app: &mut App) -> std::io::Result<()> {
    if app.status.capture {
        app.message = Some(("Packet capture is already on.".into(), Color::Green));
        return Ok(());
    }
    ratatui::restore();
    println!(
        "\nEnabling packet capture: copies tcpdump and btmon into the lab folder and lets them capture."
    );
    println!("Your system asks for your password now (a dialog, or here in the terminal)...\n");
    let r = env::enable_capture();
    *terminal = ratatui::init();
    app.status = status();
    app.message = Some(match r {
        Ok(()) => ("Packet capture enabled.".into(), Color::Green),
        Err(e) => (
            format!("Packet capture not enabled: {}", e.trim()),
            Color::Red,
        ),
    });
    Ok(())
}

fn draw(f: &mut Frame, app: &mut App) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(5),
        Constraint::Length(2),
    ])
    .areas(f.area());
    draw_header(f, app, header);
    match &app.mode {
        Mode::Browse => draw_browse(f, app, body),
        Mode::Running => draw_running(f, app, body),
        Mode::Questions(_) => draw_questions(f, app, body),
        Mode::Setup(_) => draw_setup(f, app, body),
    }
    let keys = match app.mode {
        Mode::Browse => {
            "↑↓ choose scenario   Enter start   p phone details   a answer questions   c packet capture   w web page   q quit"
        }
        Mode::Running => {
            "s / Enter  STOP when you are done on the phone   d show/hide debug lines   Ctrl+C quit"
        }
        Mode::Questions(_) => {
            "↑↓ or 1-9 choose   Enter confirm   type for free-text questions   Esc answer later"
        }
        Mode::Setup(_) => {
            "↑↓ / Tab move   type to edit   Enter next / save on the last field   Esc cancel"
        }
    };
    let mut lines = vec![Line::from(keys.dark_gray())];
    if let Some((m, c)) = &app.message {
        lines.insert(
            0,
            Line::from(Span::styled(
                m.clone(),
                Style::default().fg(*c).add_modifier(Modifier::BOLD),
            )),
        );
    }
    f.render_widget(Paragraph::new(lines), footer);
}

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let s = &app.status;
    let session = lock(app.lab).session.display().to_string();
    let spans = vec![
        " Quick Share Lab ".bold().reversed(),
        "  network: ".into(),
        s.net.clone().bold(),
        "  capture: ".into(),
        if s.capture {
            "on".green()
        } else {
            "off (c)".yellow()
        },
        "  rquickshare: ".into(),
        if s.rqs {
            "ready".green()
        } else {
            "missing".red()
        },
        format!("  web: {}", app.url).dark_gray(),
    ];
    let mut second = vec![format!(" recording into {session}").dark_gray()];
    if s.app_receiving && !matches!(app.mode, Mode::Running) {
        second = vec![" ⚠ The Snaptern app is receiving: turn its Receive off (tray) so the phone only lists the lab.".red().bold()];
    }
    f.render_widget(
        Paragraph::new(vec![Line::from(spans), Line::from(second)])
            .block(Block::default().borders(Borders::BOTTOM)),
        area,
    );
}

fn draw_browse(f: &mut Frame, app: &mut App, area: Rect) {
    let [left, right] =
        Layout::horizontal([Constraint::Length(46), Constraint::Min(30)]).areas(area);
    let l = lock(app.lab);
    let items: Vec<ListItem> = scenarios::ALL
        .iter()
        .map(|sc| {
            let atts = attempts_of(&l, sc.id);
            let (dot, color) = match atts.last() {
                None => ("○", Color::DarkGray),
                Some(a) => ("●", verdict_color(a)),
            };
            let count = if atts.is_empty() {
                String::new()
            } else {
                format!(" ×{}", atts.len())
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{dot} "), Style::default().fg(color)),
                Span::styled(
                    format!("{:<3}", sc.id),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::raw(short_title(sc)),
                Span::styled(count, Style::default().fg(Color::DarkGray)),
            ]))
        })
        .collect();
    let sc = selected(app);
    let atts = attempts_of(&l, sc.id);
    let setup_missing = l.setup.phone_model.is_empty();
    drop(l);
    let list = List::new(items)
        .block(Block::bordered().title(" Scenarios (work top to bottom) "))
        .highlight_style(Style::default().bg(Color::Blue).fg(Color::White))
        .highlight_symbol("▶ ");
    f.render_stateful_widget(list, left, &mut app.list);

    let mut t: Vec<Line> = vec![
        Line::from(format!("{} · {}", sc.id, sc.title).bold()),
        Line::from(sc.group.dark_gray()),
        Line::default(),
        Line::from(sc.goal),
        Line::default(),
        Line::from(config(sc).cyan()),
        Line::default(),
        Line::from("BEFORE YOU START".bold().yellow()),
    ];
    t.extend(sc.setup.iter().map(|s| Line::from(format!("  • {s}"))));
    t.push(Line::default());
    t.push(Line::from("STEPS".bold().yellow()));
    t.extend(
        sc.steps
            .iter()
            .enumerate()
            .map(|(i, s)| Line::from(format!("  {}. {s}", i + 1))),
    );
    t.push(Line::default());
    if atts.is_empty() {
        t.push(Line::from("Not run yet.".dark_gray()));
    } else {
        t.push(Line::from("ATTEMPTS".bold().yellow()));
        for a in &atts {
            let phone = a["answers"]["phone_result"]
                .as_str()
                .or(a["answers"]["wifi_icon"].as_str())
                .unwrap_or(if a["answers"].is_null() {
                    "answers missing - press a"
                } else {
                    "answered"
                });
            t.push(Line::from(vec![
                Span::raw(format!("  #{} lab: ", a["attempt"])),
                Span::styled(
                    a["outcome"].as_str().unwrap_or("").to_string(),
                    Style::default().fg(verdict_color(a)),
                ),
                Span::raw(format!("  phone: {phone}")),
            ]));
        }
    }
    t.push(Line::default());
    if setup_missing {
        t.push(Line::from(
            "Press p first to fill in the phone details."
                .yellow()
                .bold(),
        ));
    }
    t.push(Line::from(
        format!("Press Enter to start attempt {}.", atts.len() + 1)
            .green()
            .bold(),
    ));
    f.render_widget(
        Paragraph::new(Text::from(t))
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(" What to do ")),
        right,
    );
}

fn short_title(sc: &Scenario) -> String {
    let t = sc
        .title
        .split_once(": ")
        .map(|(_, b)| b)
        .unwrap_or(sc.title);
    let prefix = match sc.direction {
        Direction::Receive => "⇠ ",
        Direction::Send => "⇢ ",
        Direction::Observe => "  ",
    };
    let mut s = format!("{prefix}{t}");
    if s.chars().count() > 36 {
        s = s.chars().take(35).collect::<String>() + "…";
    }
    s
}

fn config(sc: &Scenario) -> String {
    let mut parts = vec![direction_text(sc.direction).to_string()];
    if sc.engine != Engine::None {
        parts.push(format!("engine {:?}", sc.engine).to_lowercase());
    }
    if sc.announce != scenarios::Announce::None {
        parts.push(format!("mDNS {:?}", sc.announce).to_lowercase());
    }
    if sc.wake != scenarios::Wake::None {
        parts.push(format!("BLE wake {:?}", sc.wake).to_lowercase());
    }
    if sc.payload != scenarios::Payload::None {
        parts.push(format!("file {:?}", sc.payload).to_lowercase());
    }
    if sc.accept_delay > 0 {
        parts.push(format!("accept after {} s", sc.accept_delay));
    }
    parts.join(" · ")
}

fn ms(v: Option<u64>) -> String {
    v.map(|m| format!("{:.1}s", m as f64 / 1000.0))
        .unwrap_or_else(|| "—".into())
}

fn draw_running(f: &mut Frame, app: &mut App, area: Rect) {
    let l = lock(app.lab);
    let Some(r) = l.running.as_ref() else {
        drop(l);
        app.mode = Mode::Browse;
        return;
    };
    let sc = r.scenario;
    let m = r.ms.lock().unwrap().clone();
    let (elapsed, attempt, name) = (r.elapsed(), r.attempt, r.device_name.clone());
    drop(l);
    let [top, steps, log] = Layout::vertical([
        Constraint::Length(9),
        Constraint::Length(sc.steps.len() as u16 + 2),
        Constraint::Min(4),
    ])
    .areas(area);

    let look = match (sc.direction, sc.engine) {
        (Direction::Receive, Engine::Rquickshare) => {
            "On the phone, tap this computer's HOST NAME (rquickshare uses it)".to_string()
        }
        (Direction::Receive, _) => format!("On the phone, tap:  {name}"),
        (Direction::Send, _) => format!("Sending to the phone as:  {name}"),
        (Direction::Observe, _) => "Observing - follow the steps below".to_string(),
    };
    let progress = if m.total > 0 {
        format!(
            "{:.0} % of {:.1} MB",
            100.0 * m.bytes as f64 / m.total as f64,
            m.total as f64 / 1e6
        )
    } else {
        String::new()
    };
    let check = |v: Option<u64>, label: &str| -> Span<'static> {
        let s = format!(
            "{} {label} {}   ",
            if v.is_some() { "✓" } else { "·" },
            ms(v)
        );
        if v.is_some() {
            s.green()
        } else {
            s.dark_gray()
        }
    };
    let outcome_color = match m.outcome.as_str() {
        "success" => Color::Green,
        "running" => Color::Yellow,
        _ => Color::Red,
    };
    let lines = vec![
        Line::from(format!("{} · attempt {attempt} · {elapsed} s", sc.title).bold()),
        Line::default(),
        Line::from(look.bold().cyan()),
        Line::from(vec![
            "PIN: ".into(),
            m.pin
                .clone()
                .unwrap_or_else(|| "----".into())
                .bold()
                .magenta(),
            "   ".into(),
            progress.into(),
            "   status: ".into(),
            Span::styled(
                m.outcome.clone(),
                Style::default()
                    .fg(outcome_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            check(m.ready_ms, "ready"),
            check(m.phone_beacon_ms, "phone BLE beacon"),
            check(m.phone_query_ms, "phone mDNS query"),
            check(m.discovered_ms, "found phone"),
        ]),
        Line::from(vec![
            check(m.request_ms, "request/PIN"),
            check(m.accepted_ms, "accepted"),
            check(m.done_ms, "done"),
        ]),
        Line::from(
            format!(
                "{}{}{}",
                m.phone_ip
                    .as_ref()
                    .map(|i| format!("phone {i}  "))
                    .unwrap_or_default(),
                if m.hidden.is_empty() {
                    String::new()
                } else {
                    format!("HIDDEN devices (set phone to Everyone): {:?}  ", m.hidden)
                },
                m.error
                    .as_ref()
                    .map(|e| format!("error: {e}"))
                    .unwrap_or_default()
            )
            .dark_gray(),
        ),
    ];
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(" Running ")),
        top,
    );
    let st: Vec<Line> = sc
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| Line::from(format!("{}. {s}", i + 1)))
        .collect();
    f.render_widget(
        Paragraph::new(st)
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(" Steps ")),
        steps,
    );

    let height = log.height.saturating_sub(2) as usize;
    let lines: Vec<Line> = app
        .log
        .iter()
        .rev()
        .take(height)
        .rev()
        .map(|e| {
            let style = match e.level.as_str() {
                "milestone" => Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
                "warn" | "error" => Style::default().fg(Color::Red),
                "debug" | "trace" => Style::default().fg(Color::DarkGray),
                _ => Style::default(),
            };
            Line::from(Span::styled(
                format!("{:>6.1} {:<8} {}", e.t as f64 / 1000.0, e.src, e.msg),
                style,
            ))
        })
        .collect();
    f.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(if app.debug {
            " Live log (all) "
        } else {
            " Live log "
        })),
        log,
    );
}

fn draw_questions(f: &mut Frame, app: &App, area: Rect) {
    let Mode::Questions(q) = &app.mode else {
        return;
    };
    let question = &q.scenario.questions[q.index];
    let mut t = vec![
        Line::from(
            format!(
                "{} · attempt {} · lab outcome: {}",
                q.scenario.id, q.attempt, q.outcome
            )
            .bold(),
        ),
        Line::from(
            format!("Question {} of {}", q.index + 1, q.scenario.questions.len()).dark_gray(),
        ),
        Line::default(),
        Line::from(question.text.bold().yellow()),
        Line::default(),
    ];
    if question.options.is_empty() {
        t.push(Line::from(vec![
            "> ".cyan(),
            q.text.clone().into(),
            "█".cyan(),
        ]));
        t.push(Line::default());
        t.push(Line::from(
            "Type your answer (or leave empty) and press Enter.".dark_gray(),
        ));
    } else {
        for (i, o) in question.options.iter().enumerate() {
            let line = format!(" {} {}. {o}", if i == q.choice { "▶" } else { " " }, i + 1);
            t.push(if i == q.choice {
                Line::from(line.bold().white().on_blue())
            } else {
                Line::from(line)
            });
        }
    }
    f.render_widget(
        Paragraph::new(t)
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(" What did you see on the phone? ")),
        area,
    );
}

fn draw_setup(f: &mut Frame, app: &App, area: Rect) {
    let Mode::Setup(form) = &app.mode else { return };
    let mut t = vec![
        Line::from("Phone details (saved with every attempt)".bold()),
        Line::default(),
    ];
    for (i, label) in SETUP_LABELS.iter().enumerate() {
        let active = i == form.field;
        t.push(Line::from(if active {
            label.yellow().bold()
        } else {
            label.dark_gray()
        }));
        t.push(Line::from(vec![
            if active { "> ".cyan() } else { "  ".into() },
            form.values[i].clone().into(),
            if active { "█".cyan() } else { "".into() },
        ]));
        t.push(Line::default());
    }
    f.render_widget(
        Paragraph::new(t).block(Block::bordered().title(" Phone ")),
        area,
    );
}
