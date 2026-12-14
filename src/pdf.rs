use crate::block::{Block, Kind};
use crate::input::{Document, list_marker};
use anyhow::{Context, Result, bail};
use pdf_oxide::PdfDocument;
use pdf_oxide::layout::TextSpan;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;

const FURNITURE_SHARE: f32 = 0.3;
const LISTING_SHARE: f32 = 0.55;
const HEADING_RATIO: f32 = 1.12;
const NARROW: f32 = 0.45;
const CELL_GAP: f32 = 8.0;
const COLUMN_LINES: usize = 6;
const TINY: f32 = 0.7;
const UNFINISHED: &[&str] = &[
    "a", "an", "and", "as", "at", "by", "for", "from", "in", "into", "is", "of", "on", "or",
    "that", "the", "to", "with",
];

#[derive(Clone, Copy, Debug, Default)]
struct Style {
    mono: bool,
    math: bool,
    italic: bool,
}

#[derive(Clone, Debug)]
struct Piece {
    x0: f32,
    x1: f32,
    size: f32,
    text: String,
    style: Style,
}

#[derive(Clone, Debug)]
struct Line {
    y: f32,
    size: f32,
    pieces: Vec<Piece>,
    cells: Vec<(f32, String)>,
}

struct Page {
    number: usize,
    lines: Vec<Line>,
}

impl Line {
    fn x0(&self) -> f32 {
        self.pieces.iter().map(|p| p.x0).fold(f32::MAX, f32::min)
    }

    fn x1(&self) -> f32 {
        self.pieces.iter().map(|p| p.x1).fold(0.0, f32::max)
    }

    fn width(&self) -> f32 {
        self.x1() - self.x0()
    }

    fn text(&self) -> String {
        let mut text = String::new();
        let mut end = f32::MAX;
        for piece in &self.pieces {
            if piece.x0 - end > self.size * 0.15
                && !text.ends_with(char::is_whitespace)
                && !piece.text.starts_with(char::is_whitespace)
            {
                text.push(' ');
            }
            text.push_str(&piece.text);
            end = piece.x1;
        }
        text
    }

    fn share(&self, wanted: impl Fn(&Style) -> bool) -> f32 {
        let count = |p: &Piece| p.text.chars().filter(|c| !c.is_whitespace()).count();
        let total: usize = self.pieces.iter().map(count).sum();
        let matching: usize = self
            .pieces
            .iter()
            .filter(|p| wanted(&p.style))
            .map(count)
            .sum();
        matching as f32 / total.max(1) as f32
    }

    fn main_size(&self) -> f32 {
        let letters = |p: &Piece| p.text.chars().filter(|c| !c.is_whitespace()).count();
        let has_prose = self.pieces.iter().any(|p| !p.style.mono && letters(p) > 0);
        let counted = || {
            self.pieces
                .iter()
                .filter(|p| letters(p) > 0 && !(has_prose && p.style.mono))
        };
        let capitals = !counted().any(|p| p.text.contains(char::is_lowercase))
            && counted().any(|p| p.text.contains(char::is_uppercase));
        if capitals {
            return counted().map(|p| p.size).fold(0.0, f32::max);
        }
        let weights = counted().map(|p| ((p.size * 10.0).round() as i32, letters(p)));
        most_common(weights).unwrap_or(self.size)
    }

    fn tallest(&self) -> f32 {
        self.pieces
            .iter()
            .filter(|p| !p.text.trim().is_empty())
            .map(|p| p.size)
            .fold(self.size, f32::max)
    }

    fn shares_size_with(&self, other: &Line) -> bool {
        self.pieces
            .iter()
            .any(|a| other.pieces.iter().any(|b| same_size(a.size, b.size)))
    }

    fn is_footnote_mark_of(&self, other: &Line) -> bool {
        let text = self.text();
        let text = text.trim();
        let raised = (self.y - other.y) / other.size;
        let apart = (self.x0() - other.x1()) / other.size;
        (1..=3).contains(&text.len())
            && text.bytes().all(|c| c.is_ascii_digit())
            && (0.15..0.8).contains(&raised)
            && (-0.2..0.6).contains(&apart)
    }

    fn mono(&self) -> bool {
        self.cells.is_empty() && self.share(|s| s.mono) > 0.8
    }

    fn formula(&self) -> bool {
        let words = self
            .text()
            .split_whitespace()
            .filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() > 3)
            .count();
        self.cells.is_empty() && words <= 3 && self.share(|s| s.math) > 0.25
    }
}

fn same_size(a: f32, b: f32) -> bool {
    (a - b).abs() <= a.max(b) * 0.06
}

fn style(span: &TextSpan) -> Style {
    let name = span
        .font_name
        .split('+')
        .next_back()
        .unwrap_or_default()
        .to_lowercase();
    let has = |marks: &[&str]| marks.iter().any(|mark| name.contains(mark));
    Style {
        mono: span.is_monospace || has(&["mono", "courier", "consolas", "menlo"]),
        math: name.starts_with("cm") && !has(&["cmr", "cmbx", "cmti"])
            || has(&["math", "symbol", "msbm", "msam"]),
        italic: span.is_italic || has(&["italic", "-it", "oblique"]),
    }
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| *c != '\u{ad}' && *c != '\u{200b}' && *c != '\u{feff}')
        .map(|c| if c == '\u{a0}' { ' ' } else { c })
        .collect()
}

fn attach(lines: &mut Vec<Line>, piece: Piece, y: f32, size: f32) {
    let distance = |line: &Line| {
        line.pieces
            .iter()
            .map(|p| (piece.x0 - p.x1).max(p.x0 - piece.x1))
            .fold(f32::MAX, f32::min)
    };
    let home = lines
        .iter_mut()
        .filter(|line| {
            let tall = line.size.max(size);
            (line.y - y).abs() < tall * 0.45 && distance(line) < tall * 0.9
        })
        .min_by(|a, b| (a.y - y).abs().total_cmp(&(b.y - y).abs()));
    match home {
        Some(line) => {
            let raised = size < line.size * 0.8 && y > line.y + line.size * 0.15;
            if raised && piece.text.trim().chars().all(|c| c.is_ascii_digit()) {
                return;
            }
            let at = line.pieces.partition_point(|p| p.x0 <= piece.x0);
            line.pieces.insert(at, piece);
        }
        None => lines.push(Line {
            y,
            size,
            pieces: vec![piece],
            cells: Vec::new(),
        }),
    }
}

fn rejoin(mut lines: Vec<Line>) -> Vec<Line> {
    lines.sort_by(|a, b| a.x0().total_cmp(&b.x0()));
    let mut joined: Vec<Line> = Vec::new();
    for line in lines {
        let home = joined.iter_mut().find(|other| {
            let gap = line.x0() - other.x1();
            (other.y - line.y).abs() < line.size * 0.2
                && gap.abs() < line.size * 0.9
                && (other.size - line.size).abs() < line.size * 0.2
        });
        match home {
            Some(home) => home.pieces.extend(line.pieces),
            None => joined.push(line),
        }
    }
    joined
}

fn lines(spans: &[TextSpan]) -> Vec<Line> {
    let mut spans: Vec<&TextSpan> = spans.iter().filter(|s| !s.text.is_empty()).collect();
    spans.sort_by(|a, b| {
        let rows = b.bbox.y.total_cmp(&a.bbox.y);
        rows.then(a.bbox.x.total_cmp(&b.bbox.x))
    });
    let usual = most_common(
        spans
            .iter()
            .map(|s| ((s.font_size * 10.0) as i32, s.text.len())),
    )
    .unwrap_or(10.0);
    let mut lines: Vec<Line> = Vec::new();
    for small in [false, true] {
        for span in spans
            .iter()
            .filter(|s| (s.font_size < usual * 0.8) == small)
        {
            let piece = Piece {
                x0: span.bbox.x,
                x1: span.bbox.x + span.bbox.width,
                size: span.font_size,
                text: clean(&span.text),
                style: style(span),
            };
            attach(&mut lines, piece, span.bbox.y, span.font_size);
        }
    }
    let marks: Vec<bool> = lines
        .iter()
        .map(|line| lines.iter().any(|other| line.is_footnote_mark_of(other)))
        .collect();
    let mut marks = marks.into_iter();
    lines.retain(|_| !marks.next().unwrap_or_default());
    let mut lines = rejoin(lines);
    lines.retain(|line| !line.text().trim().is_empty());
    lines.sort_by(|a, b| b.y.total_cmp(&a.y).then(a.x0().total_cmp(&b.x0())));
    lines
}

fn gutter(lines: &[Line]) -> Option<f32> {
    let left = lines.iter().map(Line::x0).fold(f32::MAX, f32::min);
    let right = lines.iter().map(Line::x1).fold(0.0, f32::max);
    let width = right - left;
    (35..=65)
        .map(|percent| left + width * percent as f32 / 100.0)
        .filter_map(|x| {
            let full = |l: &&Line| {
                let column = if l.x1() <= x { x - left } else { right - x };
                l.width() > column * 0.6
            };
            let before = lines.iter().filter(|l| l.x1() <= x).filter(full).count();
            let after = lines.iter().filter(|l| l.x0() >= x).filter(full).count();
            let across = lines.iter().filter(|l| l.x0() < x && l.x1() > x).count();
            (before.min(after) >= COLUMN_LINES && across * 3 < before + after)
                .then_some((across, x))
        })
        .min_by_key(|(across, _)| *across)
        .map(|(_, x)| x)
}

fn arrange(lines: Vec<Line>, width: f32) -> Vec<Line> {
    let Some(x) = gutter(&lines) else {
        return join_rows(lines, width);
    };
    let mut parts: Vec<Vec<Line>> = vec![Vec::new()];
    let mut after = Vec::new();
    for line in lines {
        let last = parts.len() - 1;
        if line.x1() <= x {
            parts[last].push(line);
        } else if line.x0() >= x {
            after.push(line);
        } else {
            parts.push(std::mem::take(&mut after));
            parts.push(vec![line]);
        }
    }
    parts.push(after);
    parts
        .into_iter()
        .flat_map(|part| join_rows(part, width))
        .collect()
}

fn join_rows(lines: Vec<Line>, width: f32) -> Vec<Line> {
    let narrow = |line: &Line| line.width() < width * NARROW;
    let mut rows: Vec<Vec<Line>> = Vec::new();
    for line in lines {
        let row = rows.iter_mut().find(|row| {
            let apart =
                |cell: &Line| line.x0() > cell.x1() + CELL_GAP || cell.x0() > line.x1() + CELL_GAP;
            narrow(&line)
                && row.iter().all(|cell| narrow(cell) && apart(cell))
                && (row[0].y - line.y).abs() < line.size * 0.3
        });
        match row {
            Some(row) => {
                let at = row.partition_point(|cell| cell.x0() < line.x0());
                row.insert(at, line);
            }
            None => rows.push(vec![line]),
        }
    }
    let table: Vec<bool> = (0..rows.len())
        .map(|at| {
            let near = at.saturating_sub(2)..(at + 3).min(rows.len());
            let row = &rows[at];
            let numbered = row.last().is_some_and(|cell| {
                let text = cell.text();
                let text = text.trim();
                text.starts_with('(')
                    && text.ends_with(')')
                    && ends_with_number(&text[..text.len() - 1].replace('(', " "))
            });
            let wide = row
                .windows(2)
                .any(|pair| pair[1].x0() - pair[0].x1() > pair[0].size * 2.0);
            let company = rows[near].iter().filter(|row| row.len() > 1).count() > 2;
            row.len() > 1 && !numbered && (wide || company)
        })
        .collect();
    let mut joined = Vec::new();
    for (row, table) in rows.into_iter().zip(table) {
        let cells = row
            .iter()
            .filter(|_| table)
            .map(|cell| (cell.x0(), cell.text().trim().replace('|', "/")))
            .collect();
        joined.push(Line {
            y: row[0].y,
            size: row[0].size,
            pieces: row.into_iter().flat_map(|cell| cell.pieces).collect(),
            cells,
        });
    }
    joined
}

fn ends_with_number(text: &str) -> bool {
    text.trim_end()
        .rsplit([' ', ',', '.'])
        .next()
        .is_some_and(|last| {
            let mut parts = last.split(['-', '–']);
            parts.all(|p| {
                !p.is_empty() && p.chars().all(|c| c.is_ascii_digit() || "ivx".contains(c))
            })
        })
}

fn is_listing(page: &Page) -> bool {
    let numbered = page
        .lines
        .iter()
        .filter(|line| line.cells.is_empty() && !line.mono() && ends_with_number(&line.text()))
        .count();
    page.lines.len() >= 10 && numbered as f32 > page.lines.len() as f32 * LISTING_SHARE
}

fn drop_furniture(pages: &mut [Page]) {
    for top in [true, false] {
        let edge = |page: &Page| {
            page.lines
                .iter()
                .map(|line| line.y)
                .reduce(if top { f32::max } else { f32::min })
        };
        let mut seen: HashMap<i32, usize> = HashMap::new();
        for y in pages.iter().filter_map(&edge) {
            *seen.entry(y.round() as i32).or_default() += 1;
        }
        let Some((y, count)) = seen.into_iter().max_by_key(|(_, count)| *count) else {
            continue;
        };
        if count < 3 || (count as f32) < pages.len() as f32 * FURNITURE_SHARE {
            continue;
        }
        let at_edge = |line: &Line| (line.y - y as f32).abs() < 2.0;
        let numbered = pages
            .iter()
            .filter(|page| {
                page.lines.iter().filter(|l| at_edge(l)).any(|line| {
                    let text = line.text();
                    ends_with_number(&text) || text.trim().starts_with(|c: char| c.is_ascii_digit())
                })
            })
            .count();
        if numbered * 2 < count {
            continue;
        }
        for page in pages.iter_mut() {
            page.lines.retain(|line| !at_edge(line));
        }
    }
}

fn most_common(values: impl Iterator<Item = (i32, usize)>) -> Option<f32> {
    let mut counts: HashMap<i32, usize> = HashMap::new();
    for (value, weight) in values {
        *counts.entry(value).or_default() += weight;
    }
    counts
        .into_iter()
        .max_by_key(|(value, count)| (*count, *value))
        .map(|(value, _)| value as f32 / 10.0)
}

struct Measure {
    body: f32,
    leading: HashMap<i32, f32>,
}

impl Measure {
    fn new(pages: &[Page]) -> Self {
        let lines = || pages.iter().flat_map(|page| &page.lines);
        let key = |size: f32| (size * 10.0).round() as i32;
        let body = most_common(lines().map(|l| (key(l.size), l.text().len()))).unwrap_or(10.0);
        let mut gaps: HashMap<i32, Vec<(i32, usize)>> = HashMap::new();
        for page in pages {
            for pair in page.lines.windows(2) {
                let gap = pair[0].y - pair[1].y;
                if key(pair[0].size) == key(pair[1].size) && gap > 0.0 && gap < pair[0].size * 3.0 {
                    gaps.entry(key(pair[0].size))
                        .or_default()
                        .push((key(gap), 1));
                }
            }
        }
        let leading = gaps
            .into_iter()
            .filter_map(|(size, gaps)| most_common(gaps.into_iter()).map(|gap| (size, gap)))
            .collect();
        Self { body, leading }
    }

    fn leading(&self, size: f32) -> f32 {
        let usual = self.leading.get(&((size * 10.0).round() as i32)).copied();
        usual.unwrap_or(size * 1.25).clamp(size, size * 2.5)
    }

    fn heading(&self, line: &Line) -> bool {
        line.cells.is_empty() && line.size >= self.body * HEADING_RATIO && !line.mono()
    }
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end()
        .trim_end_matches(['"', '”', '’', ')', '\''])
        .ends_with(['.', '!', '?', ':', '…'])
}

fn ends_mid_phrase(text: &str) -> bool {
    text.ends_with(['-', '‐', ','])
        || text
            .split_whitespace()
            .next_back()
            .is_some_and(|word| UNFINISHED.contains(&word))
}

fn heading_level(ratio: f32) -> usize {
    match ratio {
        r if r >= 2.0 => 1,
        r if r >= 1.65 => 2,
        r if r >= 1.4 => 3,
        _ => 4,
    }
}

struct Group {
    kind: Kind,
    lines: Vec<Line>,
}

#[derive(Clone, Copy)]
struct Edges {
    same_size: f32,
    any_size: f32,
}

fn starts_group(
    previous: &Line,
    line: &Line,
    group: &Group,
    edges: Edges,
    measure: &Measure,
) -> bool {
    let gap = previous.y - line.y;
    let ended = ends_sentence(&previous.text());
    let ends_before = |right: f32| previous.x1() < right - (right - previous.x0()) * 0.1;
    let text = line.text();
    let continues =
        !ended && !ends_before(edges.any_size) && text.trim_start().starts_with(char::is_lowercase);
    let leading = measure
        .leading(previous.size)
        .max(measure.leading(line.size));
    let allowed = leading * if continues { 1.6 } else { 1.28 };
    if gap < -line.size || gap > allowed {
        return true;
    }
    let unrelated = !continues && !line.mono() && !line.shares_size_with(previous);
    let resized = !same_size(previous.size, line.size);
    if resized && (ended || ends_before(edges.any_size) || unrelated) {
        return true;
    }
    let numbered = matches!(&group.kind, Kind::Item(marker) if marker != "-");
    if let Some((marker, _)) = list_marker(text.trim_start())
        && (marker == "-" || numbered || ends_sentence(&previous.text()))
    {
        return true;
    }
    let short = ends_before(edges.same_size);
    let shifted = line.x0() - previous.x0();
    let hanging = matches!(group.kind, Kind::Item(_)) && group.lines.len() == 1;
    if ends_sentence(&previous.text()) && shifted > 6.0 && !hanging {
        return true;
    }
    short && (shifted.abs() > 6.0 && !hanging || ends_sentence(&previous.text()))
}

fn group(page: Page, measure: &Measure) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let lines = page.lines;
    let right_edge = |line: &Line, tolerance: f32| {
        let mut ends: Vec<f32> = lines
            .iter()
            .filter(|other| {
                (other.size - line.size).abs() < tolerance
                    && other.x0() < line.x1()
                    && other.x1() > line.x0()
            })
            .map(Line::x1)
            .collect();
        ends.sort_by(f32::total_cmp);
        ends[(ends.len() - 1) * 4 / 5]
    };
    let edges_of = |line: &Line| Edges {
        same_size: right_edge(line, 0.6),
        any_size: right_edge(line, f32::MAX),
    };
    for (at, line) in lines.iter().enumerate() {
        let inline_code = line.mono()
            && at > 0
            && !lines[at - 1].mono()
            && lines[at - 1].cells.is_empty()
            && !lines.get(at + 1).is_some_and(Line::mono)
            && lines[at - 1].y - line.y < measure.leading(lines[at - 1].size) * 1.28;
        let wanted = if !line.cells.is_empty() {
            Kind::Row
        } else if line.mono() && !inline_code {
            Kind::Code
        } else if measure.heading(line) {
            Kind::Heading(1)
        } else if line.formula() {
            Kind::Formula
        } else {
            Kind::Paragraph
        };
        if let Some(open) = groups.last_mut() {
            let previous = &open.lines[open.lines.len() - 1];
            let gap = previous.y - line.y;
            let same = match (&open.kind, &wanted) {
                (Kind::Code, Kind::Code) => gap > 0.0 && gap < line.size * 3.5,
                (Kind::Formula, Kind::Formula) => gap.abs() < line.size * 2.5,
                (Kind::Heading(_), Kind::Heading(_)) => {
                    (previous.size - line.size).abs() < 0.6
                        && gap > 0.0
                        && gap < line.tallest() * 1.6
                }
                (Kind::Paragraph | Kind::Item(_), Kind::Paragraph) => {
                    !starts_group(previous, line, open, edges_of(previous), measure)
                }
                _ => false,
            };
            if same {
                open.lines.push(line.clone());
                continue;
            }
        }
        let kind = match (wanted, list_marker(line.text().trim_start())) {
            (Kind::Paragraph, Some((marker, _))) => Kind::Item(marker),
            (kind, _) => kind,
        };
        groups.push(Group {
            kind,
            lines: vec![line.clone()],
        });
    }
    for group in &mut groups {
        let text = group.lines[0].text();
        let looks_like_code = text.contains(['{', '}', '(', ';', '=', '<', '_', '/', '$', '#']);
        if group.kind == Kind::Code && group.lines.len() == 1 && !looks_like_code {
            group.kind = Kind::Paragraph;
        }
    }
    groups
}

fn rows(groups: Vec<Group>) -> Vec<Group> {
    let mut merged: Vec<Group> = Vec::new();
    for group in groups {
        let line = &group.lines[0];
        let pieces = if line.cells.is_empty() {
            vec![(line.x0(), line.text().trim().to_string())]
        } else {
            line.cells.clone()
        };
        let wrapped = merged.last().is_some_and(|last| {
            let row = &last.lines[0];
            let gap = row.y - line.y;
            last.kind == Kind::Row
                && group.lines.len() == 1
                && matches!(group.kind, Kind::Row | Kind::Paragraph | Kind::Code)
                && gap < line.size.max(row.size) * 1.4
                && pieces.len() < row.cells.len()
        });
        if !wrapped {
            merged.push(group);
            continue;
        }
        let at = merged.len() - 1;
        let row = &mut merged[at].lines[0];
        for (x, text) in &pieces {
            let cell = row.cells.partition_point(|(start, _)| *start <= x + 4.0);
            let cell = &mut row.cells[cell.saturating_sub(1)].1;
            cell.push(' ');
            cell.push_str(text);
        }
        row.y = line.y;
    }
    merged
}

fn vocabulary(pages: &[Page]) -> HashSet<String> {
    pages
        .iter()
        .flat_map(|page| &page.lines)
        .flat_map(|line| {
            let text = line.text().to_lowercase();
            let mut words: Vec<String> = text.split_whitespace().map(bare).collect();
            if text.trim_end().ends_with(['-', '‐']) {
                words.pop();
            }
            words
        })
        .filter(|word| !word.is_empty())
        .collect()
}

fn bare(word: &str) -> String {
    word.replace('‐', "-")
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

fn append(text: &mut String, next: &str, words: &HashSet<String>) {
    let next = next.trim_start();
    let kept = text.trim_end().len();
    text.truncate(kept);
    let Some(stem) = text.strip_suffix(['-', '‐']) else {
        let head = text.split_whitespace().next_back().unwrap_or_default();
        let tail = next.split_whitespace().next().unwrap_or_default();
        if head.contains(['.', '_', '/'])
            && !ends_sentence(head)
            && words.contains(&bare(&format!("{head}{tail}")))
        {
            text.push_str(next);
            return;
        }
        if !text.is_empty() && !text.ends_with(['—', '/']) && !next.starts_with('—') {
            text.push(' ');
        }
        text.push_str(next);
        return;
    };
    let head = stem.split_whitespace().next_back().unwrap_or_default();
    let tail = next.split_whitespace().next().unwrap_or_default();
    let solid = words.contains(&bare(&format!("{head}{tail}")));
    let dashed = words.contains(&bare(&format!("{head}-{tail}")));
    let starts_lower = next.starts_with(char::is_lowercase);
    let stem = stem.to_string();
    *text = stem;
    if !starts_lower || dashed && !solid {
        text.push('-');
    }
    text.push_str(next);
}

fn italics(lines: &[Line], words: &HashSet<String>) -> Vec<String> {
    let mut found = Vec::new();
    let mut open = String::new();
    for line in lines {
        for (at, piece) in line.pieces.iter().enumerate() {
            if piece.style.italic && !piece.style.mono {
                if at == 0 {
                    append(&mut open, &piece.text, words);
                } else {
                    open.push_str(&piece.text);
                }
            } else if !piece.text.trim().is_empty() && !open.is_empty() {
                found.push(std::mem::take(&mut open));
            }
        }
    }
    found.push(open);
    found.retain(|phrase| !phrase.trim().is_empty());
    found
}

fn to_block(group: Group, words: &HashSet<String>) -> Block {
    let mut block = Block::new(group.kind, "");
    if block.kind == Kind::Row {
        let cells: Vec<&str> = group.lines[0].cells.iter().map(|c| c.1.as_str()).collect();
        block.text = cells.join(" | ");
        return block;
    }
    if matches!(block.kind, Kind::Code | Kind::Formula) {
        let left = group.lines.iter().map(Line::x0).fold(f32::MAX, f32::min);
        let code: Vec<String> = group
            .lines
            .iter()
            .map(|line| {
                let indent = ((line.x0() - left) / (line.size * 0.5)).round() as usize;
                format!("{}{}", " ".repeat(indent), line.text().trim_end())
            })
            .collect();
        block.text = code.join("\n");
        return block;
    }
    let whole_italic = group
        .lines
        .iter()
        .all(|line| line.share(|s| s.italic) > 0.8);
    if !whole_italic {
        block.phrases = italics(&group.lines, words);
    }
    for line in &group.lines {
        append(&mut block.text, &line.text(), words);
        block.codes.extend(
            line.pieces
                .iter()
                .filter(|p| p.style.mono)
                .map(|p| p.text.trim().to_string())
                .filter(|code| code.chars().any(char::is_alphabetic)),
        );
    }
    block.text = block.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let (Kind::Item(_), Some((_, rest))) = (&block.kind, list_marker(&block.text)) {
        block.text = rest.to_string();
    }
    block
}

fn assemble(mut pages: Vec<Page>) -> Document {
    drop_furniture(&mut pages);
    let skipped_pages: Vec<usize> = pages
        .iter()
        .filter(|page| is_listing(page))
        .map(|page| page.number)
        .collect();
    pages.retain(|page| !skipped_pages.contains(&page.number));
    let measure = Measure::new(&pages);
    for page in &mut pages {
        page.lines.retain(|line| line.size >= measure.body * TINY);
        for line in &mut page.lines {
            line.size = line.main_size();
        }
    }
    let measure = Measure::new(&pages);
    let words = vocabulary(&pages);

    let mut blocks: Vec<(Block, f32)> = Vec::new();
    for page in pages {
        let mut first = true;
        for group in rows(group(page, &measure)) {
            let size = group.lines[0].size;
            let mut block = to_block(group, &words);
            if let Kind::Heading(level) = &mut block.kind {
                *level = heading_level(size / measure.body);
            }
            let continues = first && block.kind == Kind::Paragraph;
            first = false;
            if continues
                && let Some((last, last_size)) = blocks.last_mut()
                && matches!(last.kind, Kind::Paragraph | Kind::Item(_))
                && (*last_size - size).abs() < 0.3
                && !ends_sentence(&last.text)
                && (ends_mid_phrase(&last.text) || block.text.starts_with(char::is_lowercase))
            {
                append(&mut last.text, &block.text, &words);
                last.codes.extend(block.codes);
                last.phrases.extend(block.phrases);
                continue;
            }
            if !block.text.is_empty() {
                blocks.push((block, size));
            }
        }
    }
    Document {
        blocks: blocks.into_iter().map(|(block, _)| block).collect(),
        skipped_pages,
    }
}

pub fn read(bytes: Vec<u8>, range: Option<RangeInclusive<usize>>) -> Result<Document> {
    let document = PdfDocument::from_bytes(bytes).context("cannot open the PDF")?;
    let count = document.page_count().context("cannot open the PDF")?;
    let range = range.unwrap_or(1..=count);
    if *range.start() == 0 || *range.end() > count || range.is_empty() {
        bail!("--pages must be between 1 and {count}");
    }
    let mut pages = Vec::new();
    for number in range {
        let spans = document
            .extract_spans(number - 1)
            .with_context(|| format!("cannot read page {number}"))?;
        let width = document
            .extract_page_text(number - 1)
            .map_or(612.0, |page| page.page_width);
        pages.push(Page {
            number,
            lines: arrange(lines(&spans), width),
        });
    }
    if pages.iter().all(|page| page.lines.is_empty()) {
        bail!("the PDF has no text layer; scanned pages are not supported");
    }
    Ok(assemble(pages))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Style = Style {
        mono: false,
        math: false,
        italic: false,
    };

    fn line(x0: f32, x1: f32, y: f32, size: f32, text: &str, style: Style) -> Line {
        Line {
            y,
            size,
            pieces: vec![Piece {
                x0,
                x1,
                size,
                text: text.to_string(),
                style,
            }],
            cells: Vec::new(),
        }
    }

    fn plain(x0: f32, x1: f32, y: f32, text: &str) -> Line {
        line(x0, x1, y, 10.0, text, PLAIN)
    }

    fn page(number: usize, lines: Vec<Line>) -> Page {
        Page {
            number,
            lines: arrange(lines, 500.0),
        }
    }

    fn seen(document: &Document) -> Vec<(Kind, &str)> {
        document
            .blocks
            .iter()
            .map(|b| (b.kind.clone(), b.text.as_str()))
            .collect()
    }

    #[test]
    fn rebuilds_paragraphs_headings_and_code() {
        let mono = Style {
            mono: true,
            ..PLAIN
        };
        let document = assemble(vec![
            page(
                1,
                vec![
                    line(70.0, 200.0, 600.0, 18.0, "Saga Patterns", PLAIN),
                    plain(70.0, 430.0, 580.0, "A saga coordinates several distrib‐"),
                    plain(70.0, 430.0, 567.0, "uted transactions and it is a well-"),
                    plain(70.0, 200.0, 554.0, "known pattern."),
                    plain(
                        70.0,
                        430.0,
                        535.0,
                        "The next paragraph talks about well-known",
                    ),
                    plain(70.0, 430.0, 522.0, "things and continues over the"),
                ],
            ),
            page(
                2,
                vec![
                    plain(70.0, 200.0, 600.0, "page break."),
                    line(70.0, 100.0, 580.0, 8.5, "{", mono),
                    line(87.0, 200.0, 570.0, 8.5, "\"id\": 1", mono),
                    line(70.0, 100.0, 560.0, 8.5, "}", mono),
                ],
            ),
        ]);
        assert_eq!(
            seen(&document),
            [
                (Kind::Heading(2), "Saga Patterns"),
                (
                    Kind::Paragraph,
                    "A saga coordinates several distributed transactions and it is a well-known pattern."
                ),
                (
                    Kind::Paragraph,
                    "The next paragraph talks about well-known things and continues over the page break."
                ),
                (Kind::Code, "{\n    \"id\": 1\n}"),
            ]
        );
    }

    #[test]
    fn joins_table_cells_by_row_but_not_columns_of_prose() {
        let mut cells = Vec::new();
        for (column, names) in [["Name", "Login", "Survey"], ["Size", "2%", "3%"]]
            .iter()
            .enumerate()
        {
            for (row, name) in names.iter().enumerate() {
                let x = 70.0 + column as f32 * 100.0;
                cells.push(plain(x, x + 40.0, 500.0 - row as f32 * 17.0, name));
            }
        }
        let document = assemble(vec![page(1, cells)]);
        assert_eq!(
            seen(&document),
            [
                (Kind::Row, "Name | Size"),
                (Kind::Row, "Login | 2%"),
                (Kind::Row, "Survey | 3%"),
            ]
        );

        let mut prose = Vec::new();
        for x in [20.0, 260.0] {
            for row in 0..8 {
                prose.push(plain(x, x + 220.0, 500.0 - row as f32 * 12.0, "some prose"));
            }
        }
        let columns = page(1, prose).lines;
        assert!(columns.iter().all(|line| line.cells.is_empty()));
        let starts: Vec<f32> = columns.iter().map(Line::x0).collect();
        assert_eq!(starts, [[20.0; 8], [260.0; 8]].concat());
    }

    #[test]
    fn drops_footers_and_index_pages() {
        let mut pages: Vec<Page> = (1..=4)
            .map(|n| {
                let footer = format!("Chapter {n} | {n}");
                page(
                    n,
                    vec![
                        plain(70.0, 300.0, 500.0, "A complete sentence."),
                        plain(300.0, 430.0, 43.0, &footer),
                    ],
                )
            })
            .collect();
        let index = (0..12)
            .map(|n| plain(70.0, 200.0, 600.0 - n as f32 * 12.0, "coupling, 66, 68-70"))
            .collect();
        pages.push(page(5, index));
        let document = assemble(pages);
        assert_eq!(document.skipped_pages, [5]);
        assert_eq!(document.blocks.len(), 4);
        assert!(
            document
                .blocks
                .iter()
                .all(|b| b.text == "A complete sentence.")
        );
    }

    #[test]
    fn separates_bullets() {
        let document = assemble(vec![page(
            1,
            vec![
                plain(70.0, 430.0, 500.0, "It brings the following:"),
                plain(80.0, 430.0, 487.0, "• Better fault tolerance for"),
                plain(90.0, 200.0, 474.0, "customers"),
                plain(80.0, 300.0, 461.0, "• Scalability"),
            ],
        )]);
        assert_eq!(
            seen(&document),
            [
                (Kind::Paragraph, "It brings the following:"),
                (
                    Kind::Item("-".into()),
                    "Better fault tolerance for customers"
                ),
                (Kind::Item("-".into()), "Scalability"),
            ]
        );
    }

    fn code_line(x: f32, y: f32, code: (&str, f32, Style), rest: &str) -> Line {
        let (word, size, style) = code;
        let middle = x + word.len() as f32 * 6.0;
        let mut made = line(x, middle, y, size, word, style);
        if !rest.is_empty() {
            made.pieces.push(Piece {
                x0: middle,
                x1: 430.0,
                size: 10.0,
                text: rest.to_string(),
                style: PLAIN,
            });
        }
        made
    }

    #[test]
    fn keeps_sentences_whole_at_any_inline_size() {
        let mono = Style {
            mono: true,
            ..PLAIN
        };
        for size in [7.5, 8.0, 9.3, 10.0, 11.6] {
            for style in [PLAIN, mono] {
                let document = assemble(vec![page(
                    1,
                    vec![
                        plain(70.0, 430.0, 500.0, "It is communicating with a"),
                        code_line(
                            70.0,
                            487.0,
                            ("Rectangle", size, style),
                            ", so it fails. The",
                        ),
                        code_line(70.0, 474.0, ("User", size, style), " depends on the types"),
                        plain(70.0, 200.0, 461.0, "it uses."),
                    ],
                )]);
                assert_eq!(
                    seen(&document),
                    [(
                        Kind::Paragraph,
                        "It is communicating with a Rectangle, so it fails. The User depends on the types it uses."
                    )],
                    "{size} {style:?}"
                );
                let codes: &[&str] = if style.mono {
                    &["Rectangle", "User"]
                } else {
                    &[]
                };
                assert_eq!(document.blocks[0].codes, codes);
            }
        }
    }

    #[test]
    fn keeps_a_line_of_only_inline_code_in_its_sentence() {
        let mono = Style {
            mono: true,
            ..PLAIN
        };
        let document = assemble(vec![page(
            1,
            vec![
                plain(70.0, 430.0, 500.0, "The component depends on the"),
                code_line(70.0, 487.0, ("FinancialReportGenerator", 8.0, mono), ""),
                plain(70.0, 200.0, 474.0, "interface."),
            ],
        )]);
        assert_eq!(
            seen(&document),
            [(
                Kind::Paragraph,
                "The component depends on the FinancialReportGenerator interface."
            )]
        );
    }

    #[test]
    fn keeps_captions_apart_from_text() {
        for end in [250.0, 430.0] {
            let document = assemble(vec![page(
                1,
                vec![
                    line(70.0, end, 500.0, 8.0, "Figure 1 The famous problem", PLAIN),
                    plain(70.0, 430.0, 488.0, "In this example the text goes"),
                    plain(70.0, 200.0, 475.0, "on."),
                ],
            )]);
            assert_eq!(document.blocks.len(), 2, "{end}");
        }
    }

    #[test]
    fn keeps_headings_made_of_code_words() {
        let mono = Style {
            mono: true,
            ..PLAIN
        };
        let mut heading = line(70.0, 90.0, 520.0, 12.0, "4.7 Using ", PLAIN);
        heading.pieces.push(Piece {
            x0: 90.0,
            x1: 200.0,
            size: 10.0,
            text: "TryFrom TryInto".to_string(),
            style: mono,
        });
        let document = assemble(vec![page(
            1,
            vec![
                heading,
                plain(70.0, 430.0, 505.0, "In addition to the other traits"),
                plain(70.0, 200.0, 492.0, "there are two more."),
            ],
        )]);
        assert_eq!(
            seen(&document),
            [
                (Kind::Heading(4), "4.7 Using TryFrom TryInto"),
                (
                    Kind::Paragraph,
                    "In addition to the other traits there are two more."
                ),
            ]
        );
    }

    #[test]
    fn joins_headings_in_small_capitals() {
        let small_capitals = |y: f32, first: &str, rest: &str| {
            let mut made = line(70.0, 80.0, y, 14.0, first, PLAIN);
            made.pieces.push(Piece {
                x0: 80.0,
                x1: 300.0,
                size: 10.5,
                text: rest.to_string(),
                style: PLAIN,
            });
            made
        };
        let document = assemble(vec![page(
            1,
            vec![
                small_capitals(540.0, "S", "TARTING WITH THE"),
                small_capitals(522.0, "B", "RICKS"),
                plain(70.0, 430.0, 490.0, "The body text is here and goes"),
                plain(70.0, 430.0, 477.0, "on for a while so that it is the"),
                plain(70.0, 200.0, 464.0, "usual size."),
            ],
        )]);
        assert_eq!(
            seen(&document)[0],
            (Kind::Heading(3), "STARTING WITH THE BRICKS")
        );
    }

    #[test]
    fn continues_a_phrase_on_the_next_page() {
        let document = assemble(vec![
            page(
                1,
                vec![plain(70.0, 430.0, 60.0, "The interface between the")],
            ),
            page(
                2,
                vec![plain(70.0, 430.0, 600.0, "Interactor and the rest.")],
            ),
        ]);
        assert_eq!(
            seen(&document),
            [(
                Kind::Paragraph,
                "The interface between the Interactor and the rest."
            )]
        );
    }

    #[test]
    fn drops_raised_footnote_marks_only() {
        let span = |text: &str, x: f32, y: f32, width: f32| TextSpan {
            text: text.to_string(),
            bbox: pdf_oxide::geometry::Rect::new(x, y, width, 10.0),
            font_size: 10.0,
            ..TextSpan::default()
        };
        let found = lines(&[
            span("the behavior of P is", 70.0, 500.0, 360.0),
            span("1", 290.0, 487.7, 5.0),
            span("unchanged for every T.", 70.0, 483.0, 220.0),
            span("42", 70.0, 440.0, 10.0),
        ]);
        let texts: Vec<String> = found.iter().map(Line::text).collect();
        assert_eq!(
            texts,
            ["the behavior of P is", "unchanged for every T.", "42"]
        );
    }
}
