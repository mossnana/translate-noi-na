pub mod chat;
mod input;
mod mascot;
mod plain;
mod wrap;

use crate::status::{Mood, Status, clock};
use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use plain::Plain;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Paragraph};
use ratatui::{Frame, Terminal};
use std::env;
use std::io::{Stderr, stderr};
use std::time::{Duration, Instant};

const FRAME_TIME: Duration = Duration::from_millis(100);
const PLAIN_TIME: Duration = Duration::from_millis(200);
const FAREWELL: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy)]
pub struct Look {
    color: bool,
    mascot: bool,
}

impl Look {
    pub fn new(mascot: bool) -> Self {
        let color = env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
        Self { color, mascot }
    }

    fn paint(self, color: Color) -> Style {
        if self.color {
            Style::new().fg(color)
        } else {
            Style::new()
        }
    }

    fn dim(self) -> Style {
        if self.color {
            self.paint(Color::DarkGray)
        } else {
            Style::new().add_modifier(Modifier::DIM)
        }
    }
}

struct RawMode;

impl RawMode {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        let guard = Self;
        execute!(stderr(), EnterAlternateScreen)?;
        Ok(guard)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = execute!(stderr(), LeaveAlternateScreen, crossterm::cursor::Show);
        let _ = disable_raw_mode();
    }
}

pub struct Screen {
    terminal: Terminal<CrosstermBackend<Stderr>>,
    look: Look,
    tick: usize,
    _raw: RawMode,
}

impl Screen {
    fn open(look: Look) -> Result<Self> {
        let raw = RawMode::enter()?;
        Ok(Self {
            terminal: Terminal::new(CrosstermBackend::new(stderr()))?,
            look,
            tick: 0,
            _raw: raw,
        })
    }

    fn show(&mut self, status: &Status) -> Result<bool> {
        let (look, tick) = (self.look, self.tick);
        self.terminal
            .draw(|frame| draw(frame, status, look, tick))?;
        self.tick += 1;
        wait_for_quit()
    }
}

fn wait_for_quit() -> Result<bool> {
    let deadline = Instant::now() + FRAME_TIME;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        if !event::poll(left)? {
            break;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if control => return Ok(true),
            KeyCode::Char('q' | 'Q' | 'ๆ') | KeyCode::Esc => return Ok(true),
            _ => {}
        }
    }
    Ok(false)
}

pub enum Display {
    Full(Box<Screen>),
    Plain(Plain),
}

impl Display {
    pub fn plain() -> Self {
        Self::Plain(Plain::new())
    }

    pub fn full(look: Look) -> Self {
        Screen::open(look).map_or_else(|_| Self::plain(), |screen| Self::Full(Box::new(screen)))
    }

    pub fn patience(&self) -> Duration {
        match self {
            Self::Full(_) => Duration::ZERO,
            Self::Plain(_) => PLAIN_TIME,
        }
    }

    pub fn show(&mut self, status: &Status) -> bool {
        let shown = match self {
            Self::Full(screen) => screen.show(status),
            Self::Plain(plain) => {
                plain.show(status);
                Ok(false)
            }
        };
        shown.unwrap_or_else(|_| {
            *self = Self::plain();
            false
        })
    }

    pub fn farewell(&mut self, status: &Status) {
        let since = Instant::now();
        while matches!(self, Self::Full(_)) && since.elapsed() < FAREWELL {
            if self.show(status) {
                return;
            }
        }
    }
}

fn draw(frame: &mut Frame, status: &Status, look: Look, tick: usize) {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(look.paint(Color::Green))
        .title(Line::styled(
            " Translate Noi Na ",
            look.paint(Color::LightGreen).add_modifier(Modifier::BOLD),
        ))
        .title(Line::from(format!(" {} ", wrap::shorten(&status.source, 40))).right_aligned());
    let outer = block.inner(frame.area());
    frame.render_widget(block, frame.area());
    let area = Rect {
        x: outer.x + 1,
        width: outer.width.saturating_sub(2),
        ..outer
    };

    let facts = facts(status, look);
    let with_mascot = look.mascot && area.width >= 52 && area.height >= mascot::HEIGHT + 8;
    let top = if with_mascot {
        mascot::HEIGHT.max(facts.len() as u16)
    } else if area.height >= facts.len() as u16 + 6 {
        facts.len() as u16
    } else {
        0
    };
    let [head, _, story, bar, keys] = Layout::vertical([
        Constraint::Length(top),
        Constraint::Length(u16::from(top > 0)),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);

    if with_mascot {
        let [left, right] =
            Layout::horizontal([Constraint::Length(mascot::WIDTH + 2), Constraint::Min(0)])
                .areas(head);
        draw_mascot(frame, left, status, look, tick);
        frame.render_widget(Text::from(facts), right);
    } else if top > 0 {
        frame.render_widget(Text::from(facts), head);
    }
    draw_story(frame, story, status, look);
    draw_bar(frame, bar, status, look);
    frame.render_widget(Paragraph::new("q stop").style(look.dim()), keys);
}

fn draw_mascot(frame: &mut Frame, area: Rect, status: &Status, look: Look, tick: usize) {
    let color = match status.mood {
        Mood::Surprised(_) => Color::Red,
        _ => Color::LightGreen,
    };
    let lines: Vec<Line> = mascot::frame(status.mood, tick)
        .into_iter()
        .map(|line| Line::styled(line, look.paint(color)))
        .collect();
    frame.render_widget(Text::from(lines), area);
}

fn facts(status: &Status, look: Look) -> Vec<Line<'static>> {
    let label = |text: &str| Span::styled(format!("{text:<12}"), look.dim());
    let mut lanes = vec![label("Working")];
    for lane in 0..status.lanes {
        lanes.push(if lane < status.busy {
            Span::styled("■ ", look.paint(Color::LightGreen))
        } else {
            Span::styled("□ ", look.dim())
        });
    }
    if status.lanes == 0 {
        lanes.push(Span::raw("loading the model"));
    }
    let rate = status.rate.map_or("measuring".to_string(), |rate| {
        format!("{rate:.1} tokens/s")
    });
    let mut lines = vec![
        Line::styled(
            mascot::caption(status.mood),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Line::from(vec![
            label("Passage"),
            Span::raw(format!("{} of {}", status.done, status.total)),
        ]),
        Line::from(vec![label("Running on"), Span::raw(status.device.clone())]),
        Line::from(vec![label("Speed"), Span::raw(rate)]),
        Line::from(lanes),
    ];
    if status.failures > 0 {
        lines.push(Line::styled(
            format!("{} left in English", status.failures),
            look.paint(Color::Red),
        ));
    }
    lines
}

fn fit(text: &str, width: usize, height: usize) -> Vec<String> {
    let words: Vec<String> = text.split_inclusive(' ').map(String::from).collect();
    let mut lines = wrap::wrap(&words, width);
    if lines.len() > height {
        lines.truncate(height);
        if let Some(last) = lines.last_mut() {
            *last = wrap::shorten(&format!("{}…", last.trim_end()), width);
        }
    }
    lines
}

fn draw_story(frame: &mut Frame, area: Rect, status: &Status, look: Look) {
    let (width, height) = (area.width as usize, area.height as usize);
    let strong = look.paint(Color::White).add_modifier(Modifier::BOLD);
    let next = usize::from(height >= 6 && !status.next.is_empty()) * 2;
    let room = height - next;
    let mut lines: Vec<Line> = Vec::new();
    if status.thai.is_empty() {
        lines.extend(
            fit(&status.english, width, room)
                .into_iter()
                .map(|line| Line::styled(line, look.dim())),
        );
    } else {
        let wanted = fit(&status.thai, width, room).len();
        let spare = room.saturating_sub(wanted).max(room.saturating_sub(1) / 3);
        let english = fit(&status.english, width, spare.saturating_sub(1));
        if !english.is_empty() {
            lines.extend(
                english
                    .into_iter()
                    .map(|line| Line::styled(line, look.dim())),
            );
            lines.push(Line::default());
        }
        let left = room - lines.len();
        lines.extend(
            fit(&status.thai, width, left)
                .into_iter()
                .map(|line| Line::styled(line, strong)),
        );
    }
    if next > 0 {
        lines.resize(lines.len().max(height - 2), Line::default());
        lines.push(Line::styled(
            wrap::shorten(&format!("Next  {}", status.next), width),
            look.dim(),
        ));
    }
    frame.render_widget(Text::from(lines), area);
}

fn draw_bar(frame: &mut Frame, area: Rect, status: &Status, look: Look) {
    let left = format!("{}% ", status.percent());
    let right = match (status.mood, status.left) {
        (Mood::Goodbye, _) => " done".to_string(),
        (_, Some(left)) => format!(" about {} left", clock(left)),
        _ => " estimating".to_string(),
    };
    let width = (area.width as usize).saturating_sub(left.len() + right.len());
    let reach = |count: usize| count.min(status.total) * width / status.total.max(1);
    let written = reach(status.written);
    let done = reach(status.done).max(written);
    frame.render_widget(
        Line::from(vec![
            Span::raw(left),
            Span::styled("█".repeat(written), look.paint(Color::LightGreen)),
            Span::styled("▒".repeat(done - written), look.paint(Color::Green)),
            Span::styled("░".repeat(width - done), look.dim()),
            Span::raw(right),
        ]),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn status(mood: Mood) -> Status {
        Status {
            mood,
            source: "book.pdf".into(),
            device: "AMD Radeon RX 9060 XT".into(),
            written: 110,
            done: 124,
            total: 310,
            busy: 6,
            lanes: 8,
            rate: Some(41.25),
            left: Some(724.0),
            failures: 1,
            english: "A modular monolith keeps every component in a single deployment unit. "
                .repeat(4),
            thai: "modular monolith เก็บทุก component ไว้ใน deployment unit เดียว ".repeat(4),
            next: "Each service owns its data.".into(),
        }
    }

    fn render(status: &Status, width: u16, height: u16) -> String {
        let look = Look {
            color: true,
            mascot: true,
        };
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| draw(frame, status, look, 10))
            .unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn shows_everything_on_a_normal_terminal() {
        for mood in [
            Mood::Waking,
            Mood::Translating,
            Mood::Surprised(6),
            Mood::Goodbye,
        ] {
            let screen = render(&status(mood), 80, 24);
            println!("{screen}");
            for expected in [
                "(_)(_)",
                "124 of 310",
                "AMD Radeon RX 9060 XT",
                "41.2 tokens/s",
                "40%",
                "A modular monolith",
                "เก็บทุก",
                "Next  Each service",
            ] {
                assert!(screen.contains(expected), "{expected} missing for {mood:?}");
            }
            assert!(screen.contains(&mascot::caption(mood)));
        }
    }

    #[test]
    fn keeps_the_translation_on_small_terminals() {
        for (width, height) in [(60, 12), (40, 10), (40, 7), (30, 6)] {
            let screen = render(&status(Mood::Translating), width, height);
            println!("{screen}");
            assert!(screen.contains("modular") && screen.contains("40%"));
            assert!(screen.contains("เก็บ"), "{width}x{height}");
        }
        for width in 1..40 {
            for height in 1..30 {
                render(&status(Mood::Translating), width, height);
            }
        }
        render(&status(Mood::Translating), 250, 80);
    }

    #[test]
    fn draws_far_faster_than_the_frame_rate() {
        let status = status(Mood::Translating);
        let look = Look {
            color: true,
            mascot: true,
        };
        let mut terminal = Terminal::new(TestBackend::new(200, 60)).unwrap();
        let start = Instant::now();
        for tick in 0..100 {
            terminal
                .draw(|frame| draw(frame, &status, look, tick))
                .unwrap();
        }
        let each = start.elapsed() / 100;
        println!("{each:?} per frame");
        assert!(each < FRAME_TIME / 2);
    }
}
