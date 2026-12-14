use crate::block::{Block, Kind};
use crate::{markdown, pdf};
use anyhow::{Context, Result, bail};
use encoding_rs::{UTF_16BE, UTF_16LE, WINDOWS_1252};
use std::fs;
use std::io::{IsTerminal, Read, stdin};
use std::ops::RangeInclusive;
use std::path::Path;

const LONG_LINE: usize = 160;

#[derive(Default)]
pub struct Document {
    pub blocks: Vec<Block>,
    pub skipped_pages: Vec<usize>,
}

pub fn read(path: Option<&Path>, pages: Option<RangeInclusive<usize>>) -> Result<Document> {
    let mut bytes = Vec::new();
    match path.filter(|p| *p != Path::new("-")) {
        Some(path) => {
            bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        }
        None => {
            if stdin().is_terminal() {
                bail!("give a PDF, Markdown or text file, or pipe text in");
            }
            stdin().read_to_end(&mut bytes)?;
        }
    }
    let document = if bytes.starts_with(b"%PDF") {
        pdf::read(bytes, pages)?
    } else {
        if pages.is_some() {
            bail!("--pages only works with PDF files");
        }
        let text = decode(&bytes)?.replace("\r\n", "\n").replace('\r', "\n");
        let markdown = path.and_then(Path::extension).is_some_and(|extension| {
            ["md", "markdown"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        });
        Document {
            blocks: if markdown {
                markdown::parse(&text)
            } else {
                paragraphs(&text)
            },
            skipped_pages: Vec::new(),
        }
    };
    if !document.blocks.iter().any(Block::translatable) {
        bail!("there is no text to translate in the input");
    }
    Ok(document)
}

fn decode(bytes: &[u8]) -> Result<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return Ok(UTF_16LE.decode_without_bom_handling(rest).0.into_owned());
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return Ok(UTF_16BE.decode_without_bom_handling(rest).0.into_owned());
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    if bytes.contains(&0) {
        bail!("the input is not a PDF or a text file");
    }
    Ok(match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => WINDOWS_1252.decode(bytes).0.into_owned(),
    })
}

pub fn list_marker(line: &str) -> Option<(String, &str)> {
    if let Some(rest) = line.strip_prefix(['•', '◦', '▪', '■', '●', '–']) {
        return Some(("-".to_string(), rest.trim_start()));
    }
    if let Some(rest) = line.strip_prefix(|c| ('\u{f000}'..='\u{f0ff}').contains(&c))
        && rest.starts_with(char::is_whitespace)
    {
        return Some(("-".to_string(), rest.trim_start()));
    }
    if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some(("-".to_string(), rest.trim_start()));
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = line[digits..].strip_prefix(['.', ')'])?;
    ((1..=2).contains(&digits) && rest.starts_with(' '))
        .then(|| (format!("{}.", &line[..digits]), rest.trim_start()))
}

fn paragraphs(text: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for group in text.split("\n\n") {
        let mut open = false;
        for line in group.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if let Some((marker, rest)) = list_marker(line) {
                blocks.push(Block::new(Kind::Item(marker), rest));
                open = true;
            } else if open && line.chars().count() <= LONG_LINE {
                let last = blocks.last_mut().expect("a paragraph is open");
                last.text.push(' ');
                last.text.push_str(line);
            } else {
                blocks.push(Block::new(Kind::Paragraph, line));
                open = line.chars().count() <= LONG_LINE;
            }
        }
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_every_supported_encoding() {
        let text = "naïve “quote”";
        let wide: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(decode(text.as_bytes()).unwrap(), text);
        assert_eq!(decode(&wide).unwrap(), text);
        assert_eq!(decode(&WINDOWS_1252.encode(text).0).unwrap(), text);
        assert!(decode(&[1, 0, 2]).is_err());
    }

    #[test]
    fn recognises_symbol_font_bullets() {
        assert_eq!(
            list_marker("\u{f0a1} A point"),
            Some(("-".to_string(), "A point"))
        );
        assert_eq!(list_marker("\u{f0a1}A"), None);
    }

    #[test]
    fn joins_wrapped_lines_and_splits_lists() {
        let blocks = paragraphs("One line\nwrapped here.\n\n• first\n  more\n2. second\n\nLast");
        let seen: Vec<(Kind, &str)> = blocks
            .iter()
            .map(|b| (b.kind.clone(), b.text.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (Kind::Paragraph, "One line wrapped here."),
                (Kind::Item("-".into()), "first more"),
                (Kind::Item("2.".into()), "second"),
                (Kind::Paragraph, "Last"),
            ]
        );
    }
}
