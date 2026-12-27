use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style},
    widgets::{Block, List, ListState, Paragraph, Wrap},
};
use std::{io, process::Command, sync::mpsc, time::Duration};
use tdnext_sdk::{
    Client, Handler,
    transfer::{self, Entry},
};

enum Request {
    Discover,
    Search(u64, String),
    Send(u64, String),
}
enum Reply {
    Services(Vec<Handler>, Vec<Handler>),
    Results(Vec<Entry>),
    Sent,
}

fn request(client: &mut Client, request: Request) -> io::Result<Reply> {
    match request {
        Request::Discover => Ok(Reply::Services(
            client.handlers(transfer::SOURCE)?,
            client.handlers(transfer::RECEIVER)?,
        )),
        Request::Search(id, query) => transfer::search(client, id, &query).map(Reply::Results),
        Request::Send(id, text) => transfer::send(client, id, &text).map(|()| Reply::Sent),
    }
}

#[derive(Default)]
struct Picker {
    sources: Vec<Handler>,
    receivers: Vec<Handler>,
    query: String,
    entries: Vec<Entry>,
    selected: usize,
    refresh: bool,
    dirty: bool,
    sending: bool,
    status: String,
}

impl Picker {
    fn invalidate(&mut self) {
        self.entries.clear();
        self.selected = 0;
        self.dirty = true;
        self.status.clear();
    }
    fn selection(&self) -> Option<(u64, String)> {
        Some((
            self.receivers.first()?.instance,
            self.entries.get(self.selected)?.text.clone(),
        ))
    }
    fn update(&mut self, reply: io::Result<Reply>) {
        let sending = std::mem::take(&mut self.sending);
        if self.refresh {
            return;
        }
        match reply {
            Ok(Reply::Services(sources, receivers)) => {
                self.sources = sources;
                self.receivers = receivers;
                self.invalidate();
            }
            Ok(Reply::Results(entries)) if !self.dirty => {
                self.entries = entries;
                self.status.clear();
            }
            Ok(Reply::Results(_)) => (),
            Ok(Reply::Sent) => self.back(true),
            Err(error) if sending => {
                self.entries.clear();
                self.status =
                    format!("Delivery unknown. Check receiver before retrying (F5): {error}");
            }
            Err(error) => self.status = format!("Request failed: {error}  (F5 refresh)"),
        }
    }
    fn back(&mut self, sent: bool) {
        self.query.clear();
        self.invalidate();
        let result = std::env::var_os("TDNEXT_ZELLIJ")
            .ok_or_else(|| io::Error::other("Desktop unavailable"))
            .and_then(|core| {
                Command::new(core)
                    .args(["action", "return-to-origin"])
                    .output()
            });
        match result {
            Ok(output) if output.status.success() => self.refresh = true,
            _ => {
                self.dirty = false;
                self.status = if sent {
                    "Sent. Cannot return. Select a view from the sidebar."
                } else {
                    "Cannot return. Select a view from the sidebar."
                }
                .into();
            }
        }
    }
    fn key(&mut self, key: KeyCode) -> Option<Request> {
        if self.sending {
            return None;
        }
        match key {
            KeyCode::Esc => self.back(false),
            KeyCode::F(5) => self.refresh = true,
            KeyCode::Char(c) => {
                self.query.push(c);
                self.invalidate();
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.invalidate();
            }
            KeyCode::Tab if self.sources.len() > 1 => {
                self.sources.rotate_left(1);
                self.invalidate();
            }
            KeyCode::Left if self.receivers.len() > 1 => self.receivers.rotate_right(1),
            KeyCode::Right if self.receivers.len() > 1 => self.receivers.rotate_left(1),
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down if self.selected + 1 < self.entries.len() => self.selected += 1,
            KeyCode::Enter => {
                let (id, text) = self.selection()?;
                self.sending = true;
                self.status = "Sending…".into();
                return Some(Request::Send(id, text));
            }
            _ => (),
        }
        None
    }
    fn next_request(&mut self) -> Option<Request> {
        if std::mem::take(&mut self.refresh) {
            self.sources.clear();
            self.receivers.clear();
            self.invalidate();
            self.status = "Finding plugins…".into();
            return Some(Request::Discover);
        }
        if std::mem::take(&mut self.dirty) {
            let source = self.sources.first()?;
            self.status = "Searching…".into();
            return Some(Request::Search(source.instance, self.query.clone()));
        }
        None
    }
    fn draw(&self, frame: &mut Frame) {
        use Constraint::{Fill, Length};
        let [source, receiver, search, list, preview, footer] =
            Layout::vertical([Length(1), Length(1), Length(1), Fill(1), Fill(1), Length(1)])
                .areas(frame.area());
        let label = |handlers: &[Handler]| {
            handlers.first().map_or_else(
                || "None".to_string(),
                |h| format!("#{} {} — {}", h.instance, h.provider, h.label),
            )
        };
        frame.render_widget(
            Paragraph::new(format!("Source [Tab]: {}", label(&self.sources))),
            source,
        );
        frame.render_widget(
            Paragraph::new(format!("Receiver [←/→]: {}", label(&self.receivers))),
            receiver,
        );
        frame.render_widget(
            Paragraph::new(format!("Search: {}▏", self.query)).style(Style::new().fg(Color::Cyan)),
            search,
        );
        let rows = self
            .entries
            .iter()
            .map(|e| clean(e.text.lines().next().unwrap_or_default()));
        frame.render_stateful_widget(
            List::new(rows)
                .highlight_symbol("› ")
                .highlight_style(Style::new().fg(Color::Black).bg(Color::Cyan)),
            list,
            &mut ListState::default().with_selected(Some(self.selected)),
        );
        let text = self
            .entries
            .get(self.selected)
            .map_or("", |entry| entry.preview.as_deref().unwrap_or(&entry.text));
        frame.render_widget(
            Paragraph::new(clean(text))
                .block(Block::bordered().title(" Preview "))
                .wrap(Wrap { trim: false }),
            preview,
        );
        let hint = if !self.status.is_empty() {
            &self.status
        } else if self.sources.is_empty() {
            "No text sources. Enable a source plugin.  F5 refresh  Esc back"
        } else if self.receivers.is_empty() {
            "No text receivers. Enable a receiver plugin.  F5 refresh  Esc back"
        } else if self.entries.is_empty() {
            "No matches.  F5 refresh  Esc back"
        } else {
            "↑/↓ select  Enter send  F5 refresh  Esc back"
        };
        frame.render_widget(Paragraph::new(clean(hint)), footer);
    }
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

fn run(terminal: &mut ratatui::DefaultTerminal) -> io::Result<()> {
    let (tx, requests) = mpsc::channel();
    let (replies, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut client = Client::connect().and_then(|mut client| {
            client.ready()?;
            Ok(client)
        });
        for job in requests {
            let result = match &mut client {
                Ok(client) => request(client, job),
                Err(err) => Err(io::Error::other(err.to_string())),
            };
            if replies.send(result).is_err() {
                break;
            }
        }
    });
    let mut picker = Picker {
        refresh: true,
        ..Picker::default()
    };
    let mut pending = false;
    let mut redraw = true;
    loop {
        if let Ok(reply) = rx.try_recv() {
            pending = false;
            picker.update(reply);
            redraw = true;
        }
        if !pending && let Some(job) = picker.next_request() {
            tx.send(job).map_err(io::Error::other)?;
            pending = true;
        }
        if redraw {
            terminal.draw(|frame| picker.draw(frame))?;
            redraw = false;
        }
        if pending && !event::poll(Duration::from_millis(40))? {
            continue;
        }
        match event::read()? {
            Event::Key(key)
                if key.kind == KeyEventKind::Press
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if let Some(job) = picker.key(key.code) {
                    tx.send(job).map_err(io::Error::other)?;
                    pending = true;
                }
                redraw = true;
            }
            Event::Resize(..) => redraw = true,
            _ => (),
        }
    }
}

fn main() -> io::Result<()> {
    let result = run(&mut ratatui::init());
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_does_not_allow_repeat_enter_to_send_again() {
        let mut picker = Picker::default();
        picker.receivers.push(Handler {
            instance: 4,
            label: "Draft".into(),
            provider: "editor".into(),
        });
        picker.entries.push(Entry {
            text: "note".into(),
            preview: None,
        });
        assert!(matches!(
            picker.key(KeyCode::Enter),
            Some(Request::Send(4, _))
        ));
        picker.update(Err(io::Error::other("timeout")));
        assert!(picker.key(KeyCode::Enter).is_none());
        assert!(picker.status.contains("unknown"));
        assert!(picker.next_request().is_none());
    }

    #[test]
    fn send_original_text_only_to_selected_receiver_until_search_changes() {
        let mut picker = Picker::default();
        for instance in [5, 8] {
            picker.receivers.push(Handler {
                instance,
                label: "Insert".into(),
                provider: instance.to_string(),
            });
        }
        picker.entries.push(Entry {
            text: "第一行\nsecond".into(),
            preview: Some("short".into()),
        });
        picker.key(KeyCode::Right);
        assert_eq!(picker.selection(), Some((8, "第一行\nsecond".into())));
        picker.key(KeyCode::Char('x'));
        picker.update(Ok(Reply::Results(vec![Entry {
            text: "stale".into(),
            preview: None,
        }])));
        assert_eq!(picker.selection(), None);
    }
}
