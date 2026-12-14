use crate::check::is_thai;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, PartialEq)]
pub enum Action {
    Nothing,
    Send(String),
    Stop,
    Exit,
}

pub struct Input {
    text: String,
    cursor: usize,
    width: usize,
    history: Vec<String>,
    recalled: Option<usize>,
    draft: String,
}

fn latin(c: char) -> char {
    match c {
        'แ' => 'c',
        'ก' => 'd',
        '่' => 'j',
        'ฟ' => 'a',
        'ำ' => 'e',
        _ => c.to_ascii_lowercase(),
    }
}

impl Input {
    pub fn new() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            width: 80,
            history: Vec::new(),
            recalled: None,
            draft: String::new(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn fit(&mut self, width: usize) {
        self.width = width.max(1);
    }

    pub fn rows(&self) -> Vec<Range<usize>> {
        let mut rows = Vec::new();
        let mut start = 0;
        for line in self.text.split('\n') {
            let (mut from, mut used) = (start, 0);
            for (at, cluster) in line.grapheme_indices(true) {
                if used + cluster.width() > self.width && used > 0 {
                    rows.push(from..start + at);
                    from = start + at;
                    used = 0;
                }
                used += cluster.width();
            }
            rows.push(from..start + line.len());
            start += line.len() + 1;
        }
        rows
    }

    pub fn cursor(&self) -> (usize, usize) {
        let rows = self.rows();
        let row = rows
            .iter()
            .rposition(|row| row.start <= self.cursor)
            .unwrap_or(0);
        (row, self.text[rows[row].start..self.cursor].width())
    }

    pub fn paste(&mut self, text: &str) {
        let clean: String = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', "    ")
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .collect();
        self.insert(&clean);
    }

    pub fn key(&mut self, key: KeyEvent, busy: bool) -> Action {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char(c) if control && !alt => return self.command(latin(c), busy),
            KeyCode::Char(c) if control || !alt => self.insert(c.encode_utf8(&mut [0; 4])),
            KeyCode::Enter if alt => self.insert("\n"),
            KeyCode::Enter if self.text[..self.cursor].ends_with('\\') => {
                self.remove(self.cursor - 1..self.cursor);
                self.insert("\n");
            }
            KeyCode::Enter => return self.submit(),
            KeyCode::Esc if busy => return Action::Stop,
            KeyCode::Backspace => self.remove(self.erased()..self.cursor),
            KeyCode::Delete => self.remove(self.cursor..self.after()),
            KeyCode::Left => self.cursor = self.before(),
            KeyCode::Right => self.cursor = self.after(),
            KeyCode::Home => self.jump(false),
            KeyCode::End => self.jump(true),
            KeyCode::Up => self.climb(true),
            KeyCode::Down => self.climb(false),
            _ => {}
        }
        Action::Nothing
    }

    fn command(&mut self, letter: char, busy: bool) -> Action {
        match letter {
            'c' if busy => return Action::Stop,
            'c' if self.text.is_empty() => return Action::Exit,
            'c' => self.replace(String::new()),
            'd' if self.text.is_empty() => return Action::Exit,
            'j' => self.insert("\n"),
            'a' => self.jump(false),
            'e' => self.jump(true),
            _ => {}
        }
        Action::Nothing
    }

    fn submit(&mut self) -> Action {
        let message = self.text.trim().to_string();
        self.replace(String::new());
        match message.as_str() {
            "" => Action::Nothing,
            "/exit" => Action::Exit,
            _ => {
                if self.history.last() != Some(&message) {
                    self.history.push(message.clone());
                }
                Action::Send(message)
            }
        }
    }

    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    fn remove(&mut self, range: Range<usize>) {
        self.cursor = range.start;
        self.text.replace_range(range, "");
    }

    fn replace(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
        self.recalled = None;
    }

    fn before(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(at, _)| at)
            .take_while(|at| *at < self.cursor)
            .last()
            .unwrap_or(0)
    }

    fn after(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(at, _)| at)
            .find(|at| *at > self.cursor)
            .unwrap_or(self.text.len())
    }

    fn erased(&self) -> usize {
        match self.text[..self.cursor].chars().next_back() {
            Some(c) if is_thai(c) => self.cursor - c.len_utf8(),
            _ => self.before(),
        }
    }

    fn jump(&mut self, to_end: bool) {
        self.cursor = if to_end {
            self.text[self.cursor..]
                .find('\n')
                .map_or(self.text.len(), |at| self.cursor + at)
        } else {
            self.text[..self.cursor].rfind('\n').map_or(0, |at| at + 1)
        };
    }

    fn climb(&mut self, up: bool) {
        let rows = self.rows();
        let (row, column) = self.cursor();
        let target = if up {
            row.checked_sub(1)
        } else {
            Some(row + 1)
        };
        let Some(target) = target.filter(|at| *at < rows.len()) else {
            self.recall(up);
            return;
        };
        let range = rows[target].clone();
        let wrapped = rows
            .get(target + 1)
            .is_some_and(|next| next.start == range.end);
        let line = &self.text[range.clone()];
        let reached = line
            .grapheme_indices(true)
            .map(|(at, _)| at)
            .chain((!wrapped).then_some(line.len()))
            .take_while(|at| line[..*at].width() <= column)
            .last()
            .unwrap_or(0);
        self.cursor = range.start + reached;
    }

    fn recall(&mut self, up: bool) {
        let target = match (self.recalled, up) {
            (None, true) => self.history.len().checked_sub(1),
            (Some(at), true) => at.checked_sub(1),
            (Some(at), false) => Some(at + 1),
            (None, false) => None,
        };
        let Some(target) = target else {
            return;
        };
        if self.recalled.is_none() {
            self.draft = self.text.clone();
        }
        match self.history.get(target).cloned() {
            Some(text) => {
                self.replace(text);
                self.recalled = Some(target);
            }
            None => {
                let draft = std::mem::take(&mut self.draft);
                self.replace(draft);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(input: &mut Input, code: KeyCode) -> Action {
        input.key(KeyEvent::new(code, KeyModifiers::NONE), false)
    }

    fn control(input: &mut Input, letter: char, busy: bool) -> Action {
        let key = KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL);
        input.key(key, busy)
    }

    fn typed(text: &str) -> Input {
        let mut input = Input::new();
        for c in text.chars() {
            assert_eq!(press(&mut input, KeyCode::Char(c)), Action::Nothing);
        }
        input
    }

    #[test]
    fn edits_thai_text() {
        let mut input = typed("ที่นี่q");
        assert_eq!(input.cursor(), (0, 3));
        press(&mut input, KeyCode::Backspace);
        press(&mut input, KeyCode::Backspace);
        assert_eq!(input.text(), "ที่นี");
        press(&mut input, KeyCode::Left);
        assert_eq!(input.cursor(), (0, 1));
        press(&mut input, KeyCode::Delete);
        assert_eq!(input.text(), "ที่");
        press(&mut input, KeyCode::Home);
        press(&mut input, KeyCode::Right);
        assert_eq!(input.cursor(), (0, 1));
        press(&mut input, KeyCode::Right);
        assert_eq!(input.cursor(), (0, 1));
        for _ in 0..5 {
            press(&mut input, KeyCode::Backspace);
        }
        assert_eq!(input.text(), "");
    }

    #[test]
    fn erases_whole_symbols_outside_thai() {
        let mut input = typed("a👨‍👩‍👧");
        press(&mut input, KeyCode::Backspace);
        assert_eq!(input.text(), "a");
    }

    #[test]
    fn writes_and_moves_over_several_lines() {
        let mut input = typed("one\\");
        press(&mut input, KeyCode::Enter);
        control(&mut input, 'j', false);
        input.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT), false);
        input.paste("two\r\n\tthree\u{7}");
        assert_eq!(input.text(), "one\n\n\ntwo\n    three");
        assert_eq!(input.cursor(), (4, 9));
        press(&mut input, KeyCode::Up);
        assert_eq!(input.cursor(), (3, 3));
        press(&mut input, KeyCode::Home);
        assert_eq!(input.cursor(), (3, 0));
        assert_eq!(
            press(&mut input, KeyCode::Enter),
            Action::Send("one\n\n\ntwo\n    three".into())
        );
        assert_eq!(press(&mut input, KeyCode::Enter), Action::Nothing);
    }

    #[test]
    fn moves_over_wrapped_rows() {
        let mut input = typed("abcdefghij");
        input.fit(4);
        assert_eq!(input.rows(), [0..4, 4..8, 8..10]);
        assert_eq!(input.cursor(), (2, 2));
        press(&mut input, KeyCode::Up);
        press(&mut input, KeyCode::Up);
        assert_eq!(input.cursor(), (0, 2));
        press(&mut input, KeyCode::Right);
        press(&mut input, KeyCode::Right);
        assert_eq!(input.cursor(), (1, 0));
        press(&mut input, KeyCode::Down);
        assert_eq!(input.cursor(), (2, 0));
    }

    #[test]
    fn recalls_earlier_messages() {
        let mut input = typed("หนึ่ง");
        press(&mut input, KeyCode::Enter);
        for c in "สอง".chars() {
            press(&mut input, KeyCode::Char(c));
        }
        press(&mut input, KeyCode::Enter);
        press(&mut input, KeyCode::Char('x'));
        for expected in ["สอง", "หนึ่ง", "หนึ่ง"] {
            press(&mut input, KeyCode::Up);
            assert_eq!(input.text(), expected);
        }
        for expected in ["สอง", "x", "x"] {
            press(&mut input, KeyCode::Down);
            assert_eq!(input.text(), expected);
        }
    }

    #[test]
    fn leaves_in_the_right_order() {
        let mut input = typed("text");
        assert_eq!(control(&mut input, 'd', false), Action::Nothing);
        assert_eq!(control(&mut input, 'c', true), Action::Stop);
        assert_eq!(input.text(), "text");
        assert_eq!(control(&mut input, 'แ', false), Action::Nothing);
        assert_eq!(input.text(), "");
        assert_eq!(control(&mut input, 'c', false), Action::Exit);
        assert_eq!(control(&mut input, 'd', false), Action::Exit);
        assert_eq!(press(&mut input, KeyCode::Esc), Action::Nothing);
        input.paste("/exit");
        assert_eq!(press(&mut input, KeyCode::Enter), Action::Exit);
    }
}
