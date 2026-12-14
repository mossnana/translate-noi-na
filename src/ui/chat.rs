use super::input::{Action, Input};
use super::{Look, wrap};
use crate::chat::{Chat, Event};
use anyhow::{Result, bail};
use crossterm::cursor::{MoveToColumn, MoveUp, Show};
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event as Press, KeyEventKind,
};
use crossterm::style::{Attribute, Print, ResetColor, SetAttribute, SetForegroundColor};
use crossterm::terminal::{
    BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate, disable_raw_mode,
    enable_raw_mode, size,
};
use crossterm::{execute, queue};
use ratatui::backend::IntoCrossterm;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::VecDeque;
use std::io::{Write, stdout};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

const PATIENCE: Duration = Duration::from_millis(30);
const SETTLE: Duration = Duration::from_millis(150);
const SPIN: u128 = 100;
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const BOX_ROWS: usize = 6;
const SHOWN_QUEUE: usize = 3;
const MARGIN: usize = 2;
const FRAME_WIDTH: usize = 7;
const NARROW: usize = 12;
const KEYS: &str = "Enter translate · Ctrl+J new line · Esc stop · Ctrl+D exit";
const INVITATION: &str = "พิมพ์ภาษาไทยที่นี่";

struct Guard;

impl Guard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        let guard = Self;
        let _ = execute!(stdout(), EnableBracketedPaste);
        Ok(guard)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = execute!(stdout(), DisableBracketedPaste, Show);
        let _ = disable_raw_mode();
    }
}

struct Scene {
    look: Look,
    input: Input,
    queue: VecDeque<String>,
    finished: Vec<Line<'static>>,
    tail: String,
    begun: bool,
    busy: bool,
    ready: bool,
    stopping: bool,
    width: usize,
    height: usize,
    since: Instant,
}

impl Scene {
    fn new(look: Look) -> Self {
        Self {
            look,
            input: Input::new(),
            queue: VecDeque::new(),
            finished: Vec::new(),
            tail: String::new(),
            begun: false,
            busy: false,
            ready: false,
            stopping: false,
            width: 80,
            height: 24,
            since: Instant::now(),
        }
    }

    fn fit(&mut self, width: u16, height: u16) {
        self.width = (width as usize).max(1);
        self.height = height as usize;
        let edge = if self.width < NARROW { 1 } else { FRAME_WIDTH };
        self.input.fit(self.width.saturating_sub(edge));
        self.hear("");
    }

    fn marked(&self, first: bool, mark: &'static str, text: String) -> Line<'static> {
        let mark = if first { mark } else { "  " };
        Line::from(vec![
            Span::styled(mark, self.look.paint(Color::LightGreen)),
            Span::raw(text),
        ])
    }

    fn welcome(&mut self, device: &str) {
        self.finished.push(Line::from(vec![
            Span::styled(
                "Translate Noi Na",
                self.look
                    .paint(Color::LightGreen)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("  Thai → English · {device}"), self.look.dim()),
        ]));
        self.finished.push(Line::default());
    }

    fn ask(&mut self) -> Option<String> {
        if self.busy {
            return None;
        }
        let message = self.queue.pop_front()?;
        let width = self.width.saturating_sub(MARGIN + 1).max(1);
        let rows = message.lines().flat_map(|line| pieces(line, width));
        for (at, row) in rows.enumerate() {
            let line = self.marked(at == 0, "> ", row.trim_end().to_string());
            self.finished
                .push(line.patch_style(Style::new().add_modifier(Modifier::BOLD)));
        }
        self.finished.push(Line::default());
        self.busy = true;
        self.begun = false;
        self.stopping = false;
        Some(message)
    }

    fn hear(&mut self, text: &str) {
        self.tail.push_str(text);
        let width = self.width.saturating_sub(MARGIN + 1).max(1);
        while let Some((line, rest)) = self.tail.split_once('\n') {
            let (line, rest) = (line.to_string(), rest.to_string());
            for row in pieces(&line, width) {
                self.settle(row);
            }
            self.tail = rest;
        }
        let mut rows = pieces(&self.tail, width);
        if rows.len() > 1 {
            self.tail = rows.pop().unwrap_or_default();
            for row in rows {
                self.settle(row);
            }
        }
    }

    fn settle(&mut self, row: String) {
        let line = self.marked(!self.begun, "● ", row.trim_end().to_string());
        self.finished.push(line);
        self.begun = true;
    }

    fn close(&mut self, note: Option<&str>) {
        if !self.tail.trim().is_empty() {
            let row = std::mem::take(&mut self.tail);
            self.settle(row);
        }
        self.tail.clear();
        if let Some(note) = note {
            self.finished
                .push(Line::styled(format!("  {note}"), self.look.dim()));
        }
        self.finished.push(Line::default());
        self.busy = false;
    }

    fn live(&self) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        if self.busy {
            let spin = (self.since.elapsed().as_millis() / SPIN) as usize % SPINNER.len();
            let waiting = if self.stopping {
                Some("Stopping")
            } else if !self.ready {
                Some("Loading the model")
            } else if self.tail.is_empty() && !self.begun {
                Some("Translating")
            } else {
                None
            };
            lines.push(if let Some(waiting) = waiting {
                let text = format!("{} {waiting}", SPINNER[spin]);
                Line::styled(wrap::shorten(&text, self.width), self.look.dim())
            } else {
                self.marked(!self.begun, "● ", format!("{}▌", self.tail.trim_end()))
            });
            lines.push(Line::default());
        }
        let waiting = self.queue.iter().take(SHOWN_QUEUE).map(|message| {
            let text = format!("  Next: {}", message.replace('\n', " "));
            Line::styled(wrap::shorten(&text, self.width), self.look.dim())
        });
        lines.extend(waiting);
        if self.queue.len() > SHOWN_QUEUE {
            let text = format!("  and {} more", self.queue.len() - SHOWN_QUEUE);
            lines.push(Line::styled(
                wrap::shorten(&text, self.width),
                self.look.dim(),
            ));
        }
        lines
    }

    fn field(&self) -> (Vec<Line<'static>>, usize, usize) {
        let green = self.look.paint(Color::Green);
        let light = self.look.paint(Color::LightGreen);
        let framed = self.width >= NARROW;
        let (row, column) = self.input.cursor();
        let room = self.height.saturating_sub(4).clamp(1, BOX_ROWS);
        let top = (row + 1).saturating_sub(room);
        let empty = self.input.text().is_empty();
        let rows = self.input.rows();
        let mut lines = Vec::new();
        for (at, range) in rows.into_iter().enumerate().skip(top).take(room) {
            let (text, style) = if empty {
                let space = self.width.saturating_sub(FRAME_WIDTH);
                (wrap::shorten(INVITATION, space), self.look.dim())
            } else {
                (self.input.text()[range].to_string(), Style::new())
            };
            if !framed {
                lines.push(Line::raw(if empty { String::new() } else { text }));
                continue;
            }
            let gap = (self.width - 5).saturating_sub(text.width());
            lines.push(Line::from(vec![
                Span::styled("│", green),
                Span::styled(if at == 0 { " > " } else { "   " }, light),
                Span::styled(text, style),
                Span::raw(" ".repeat(gap)),
                Span::styled("│", green),
            ]));
        }
        if !framed {
            return (lines, row - top, column);
        }
        let edge = "─".repeat(self.width - 2);
        lines.insert(0, Line::styled(format!("╭{edge}╮"), green));
        lines.push(Line::styled(format!("╰{edge}╯"), green));
        (lines, row - top + 1, column + 4)
    }

    fn picture(&self) -> Picture {
        let (field, row, column) = self.field();
        let status = if self.ready || self.busy {
            format!("  {KEYS}")
        } else {
            "  Loading the model, you can already type".to_string()
        };
        let mut lines = self.live();
        lines.truncate(self.height.saturating_sub(field.len() + 1));
        let row = lines.len() + row;
        lines.extend(field);
        if lines.len() < self.height {
            let status = wrap::shorten(&status, self.width);
            lines.push(Line::styled(status, self.look.dim()));
        }
        Picture {
            lines,
            row,
            column: column.min(self.width - 1),
        }
    }
}

fn pieces(line: &str, width: usize) -> Vec<String> {
    let words: Vec<String> = line.split_inclusive(' ').map(String::from).collect();
    let rows = wrap::wrap(&words, width);
    if rows.is_empty() {
        return vec![String::new()];
    }
    rows
}

#[derive(Default, PartialEq)]
struct Picture {
    lines: Vec<Line<'static>>,
    row: usize,
    column: usize,
}

impl Picture {
    fn rows_above_cursor(&self, width: usize) -> usize {
        self.lines[..self.row]
            .iter()
            .map(|line| line.width().div_ceil(width).max(1))
            .sum()
    }
}

struct Painter<W: Write> {
    out: W,
    shown: Picture,
    width: usize,
}

impl<W: Write> Painter<W> {
    fn new(out: W) -> Self {
        Self {
            out,
            shown: Picture::default(),
            width: 0,
        }
    }

    fn show(&mut self, finished: &[Line], picture: Picture, width: usize) -> Result<()> {
        if finished.is_empty() && picture == self.shown && width == self.width {
            return Ok(());
        }
        queue!(self.out, BeginSynchronizedUpdate)?;
        self.up(self.shown.rows_above_cursor(width))?;
        queue!(self.out, MoveToColumn(0), Clear(ClearType::FromCursorDown))?;
        for line in finished {
            self.write(line)?;
            queue!(self.out, Print("\r\n"))?;
        }
        for (at, line) in picture.lines.iter().enumerate() {
            if at > 0 {
                queue!(self.out, Print("\r\n"))?;
            }
            self.write(line)?;
        }
        self.up(picture.lines.len().saturating_sub(picture.row + 1))?;
        queue!(
            self.out,
            MoveToColumn(picture.column as u16),
            EndSynchronizedUpdate
        )?;
        self.out.flush()?;
        self.shown = picture;
        self.width = width;
        Ok(())
    }

    fn up(&mut self, rows: usize) -> Result<()> {
        if rows > 0 {
            queue!(self.out, MoveUp(rows as u16))?;
        }
        Ok(())
    }

    fn write(&mut self, line: &Line) -> Result<()> {
        for span in &line.spans {
            let style = line.style.patch(span.style);
            if let Some(color) = style.fg {
                queue!(self.out, SetForegroundColor(color.into_crossterm()))?;
            }
            for (modifier, attribute) in [
                (Modifier::BOLD, Attribute::Bold),
                (Modifier::DIM, Attribute::Dim),
            ] {
                if style.add_modifier.contains(modifier) {
                    queue!(self.out, SetAttribute(attribute))?;
                }
            }
            queue!(self.out, Print(&span.content))?;
            if style != Style::new() {
                queue!(self.out, SetAttribute(Attribute::Reset), ResetColor)?;
            }
        }
        Ok(())
    }
}

pub fn run(chat: Chat, look: Look, device: &str) -> Result<()> {
    let _guard = Guard::enter()?;
    let mut scene = Scene::new(look);
    scene.welcome(device);
    let mut painter = Painter::new(stdout());
    let outcome = talk(&chat, &mut scene, &mut painter);
    if scene.busy {
        scene.close(None);
    }
    painter.show(&scene.finished, Picture::default(), scene.width)?;
    outcome
}

fn talk(chat: &Chat, scene: &mut Scene, painter: &mut Painter<impl Write>) -> Result<()> {
    let mut window = size()?;
    let mut resized: Option<Instant> = None;
    scene.fit(window.0, window.1);
    loop {
        let current = size()?;
        if current != window {
            window = current;
            resized = Some(Instant::now());
        }
        if resized.is_some_and(|since| since.elapsed() > SETTLE) {
            scene.fit(window.0, window.1);
            resized = None;
        }
        while let Some(event) = chat.next() {
            match event {
                Event::Ready => scene.ready = true,
                Event::Text(text) => scene.hear(&text),
                Event::Done(note) => scene.close(note),
                Event::Failed(reason) => bail!(reason),
            }
        }
        if let Some(message) = scene.ask() {
            chat.send(message);
        }
        if resized.is_none() {
            painter.show(&scene.finished, scene.picture(), scene.width)?;
            scene.finished.clear();
        }
        let mut patience = PATIENCE;
        while event::poll(patience)? {
            patience = Duration::ZERO;
            match event::read()? {
                Press::Paste(text) => scene.input.paste(&text),
                Press::Key(key) if key.kind != KeyEventKind::Release => {
                    match scene.input.key(key, scene.busy) {
                        Action::Nothing => {}
                        Action::Send(message) => scene.queue.push_back(message),
                        Action::Stop => {
                            chat.stop();
                            scene.stopping = true;
                        }
                        Action::Exit => return Ok(()),
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(width: u16, height: u16) -> Scene {
        let mut scene = Scene::new(Look {
            color: true,
            mascot: false,
        });
        scene.fit(width, height);
        scene
    }

    fn render(scene: &Scene) -> String {
        let picture = scene.picture();
        assert!(picture.lines.len() <= scene.height.max(4));
        assert!(picture.row < picture.lines.len() && picture.column < scene.width);
        let widest = picture.lines.iter().map(Line::width).max().unwrap();
        assert!(widest <= scene.width.max(4), "{widest} in {}", scene.width);
        let lines: Vec<String> = picture.lines.iter().map(ToString::to_string).collect();
        lines.join("\n")
    }

    fn finished(scene: &Scene) -> Vec<String> {
        scene.finished.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn streams_into_whole_lines() {
        let mut scene = scene(22, 24);
        scene.queue.push_back("สวัสดี".into());
        assert_eq!(scene.ask().as_deref(), Some("สวัสดี"));
        scene.ready = true;
        assert!(render(&scene).contains("Translating"));
        for piece in [
            "The sys",
            "tem stores every",
            "thing in mem",
            "ory.\n\nB",
            "ye",
        ] {
            scene.hear(piece);
        }
        assert!(render(&scene).contains("  Bye▌"));
        scene.queue.push_back("ต่อไป".into());
        assert!(scene.ask().is_none());
        assert!(render(&scene).contains("Next: ต่อไป"));
        scene.close(Some("Stopped"));
        assert_eq!(
            finished(&scene),
            [
                "> สวัสดี",
                "",
                "● The system stores",
                "  everything in",
                "  memory.",
                "  ",
                "  Bye",
                "  Stopped",
                ""
            ]
        );
        assert!(scene.ask().is_some());
    }

    #[test]
    fn draws_at_every_size() {
        for width in 1..60 {
            for height in 1..14 {
                let mut scene = scene(width, height);
                render(&scene);
                scene
                    .input
                    .paste("ระบบนี้เก็บข้อมูล\nไว้ใน cache ที่นี่ ก่อนเขียนลง database\n\nจบ");
                scene.queue.extend((0..5).map(|n| format!("ข้อความ {n}")));
                scene.ask();
                render(&scene);
                scene.ready = true;
                scene.hear("It keeps a verylongwordwithoutanyspaces and more. ");
                render(&scene);
            }
        }
    }

    #[test]
    fn keeps_the_cursor_row_in_a_full_box() {
        let mut scene = scene(40, 24);
        scene.input.paste("1\n2\n3\n4\n5\n6\n7\n8");
        let screen = render(&scene);
        assert!(screen.contains('8') && !screen.contains('2'));
    }

    #[test]
    fn finds_its_place_after_a_resize() {
        let mut scene = scene(40, 24);
        scene.input.paste("1\n2");
        let picture = scene.picture();
        assert_eq!(picture.rows_above_cursor(40), 2);
        assert_eq!(picture.rows_above_cursor(100), 2);
        assert_eq!(picture.rows_above_cursor(30), 4);
    }

    #[test]
    fn paints_only_changes_and_no_padding() {
        let scene = scene(40, 24);
        let mut painter = Painter::new(Vec::new());
        let answer = [Line::raw("ทำให้")];
        painter.show(&answer, scene.picture(), 40).unwrap();
        let painted = String::from_utf8(painter.out.clone()).unwrap();
        assert!(painted.contains("ทำให้\r\n"));
        painter.show(&[], scene.picture(), 40).unwrap();
        assert_eq!(painter.out.len(), painted.len());
    }
}
