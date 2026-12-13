use crate::block::{Block, Kind};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write, stdout};
use std::path::{Path, PathBuf};

pub struct Writer {
    sink: Box<dyn Write>,
    files: Option<(PathBuf, PathBuf)>,
    markdown: bool,
    previous: Option<Kind>,
    header_done: bool,
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

impl Writer {
    pub fn create(path: &Path, force: bool) -> Result<Self> {
        if path == Path::new("-") {
            return Ok(Self::new(Box::new(stdout()), None, false));
        }
        if path.exists() && !force {
            bail!(
                "{} already exists, use --force to replace it",
                path.display()
            );
        }
        let part = beside(path, ".part");
        let file =
            File::create(&part).with_context(|| format!("cannot write {}", part.display()))?;
        Ok(Self::new(
            Box::new(file),
            Some((part, path.to_path_buf())),
            is_markdown(path),
        ))
    }

    fn new(sink: Box<dyn Write>, files: Option<(PathBuf, PathBuf)>, markdown: bool) -> Self {
        Self {
            sink,
            files,
            markdown,
            previous: None,
            header_done: false,
        }
    }

    pub fn shows(&self, kind: &Kind) -> bool {
        self.markdown || !matches!(kind, Kind::Code | Kind::Formula)
    }

    fn render(&mut self, block: &Block, text: &str) -> String {
        let together = matches!(
            (&self.previous, &block.kind),
            (Some(Kind::Item(_)), Kind::Item(_)) | (Some(Kind::Row), Kind::Row)
        );
        let mut output = match (&self.previous, together) {
            (None, _) => String::new(),
            (_, true) => "\n".to_string(),
            (_, false) => "\n\n".to_string(),
        };
        match &block.kind {
            Kind::Heading(level) if self.markdown => {
                output.push_str(&"#".repeat((*level).clamp(1, 6)));
                output.push(' ');
                output.push_str(text);
            }
            Kind::Heading(_) | Kind::Paragraph => output.push_str(text),
            Kind::Item(marker) => {
                output.push_str(marker);
                output.push(' ');
                output.push_str(text);
            }
            Kind::Row if self.markdown => {
                output.push_str(&format!("| {text} |"));
                if !together {
                    let columns = text.matches(" | ").count() + 1;
                    output.push_str(&format!("\n|{}", "---|".repeat(columns)));
                }
            }
            Kind::Row => {
                let cells = text.split('|').map(str::trim).filter(|c| !c.is_empty());
                output.push_str(&cells.collect::<Vec<_>>().join(", "));
            }
            Kind::Code | Kind::Formula => {
                let fence = if text.contains("```") { "~~~~" } else { "```" };
                output.push_str(&format!("{fence}\n{text}\n{fence}"));
            }
        }
        self.previous = Some(block.kind.clone());
        output
    }

    pub fn write(&mut self, block: &Block, text: &str) -> Result<()> {
        if !self.shows(&block.kind) {
            return Ok(());
        }
        let output = self.render(block, text);
        self.header_done = true;
        self.sink
            .write_all(output.as_bytes())
            .and_then(|()| self.sink.flush())
            .context("cannot write the translation")
    }

    pub fn publish(mut self) -> Result<()> {
        if self.header_done {
            self.sink.write_all(b"\n")?;
        }
        self.sink.flush()?;
        drop(self.sink);
        if let Some((part, path)) = self.files {
            fs::rename(&part, &path).with_context(|| format!("cannot write {}", path.display()))?;
        }
        Ok(())
    }
}

pub fn key(model: &str, prompt: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(model.as_bytes());
    hash.update([0]);
    hash.update(prompt.as_bytes());
    hash.finalize()[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub struct Journal {
    path: PathBuf,
    file: File,
    pub known: HashMap<String, String>,
}

impl Journal {
    pub fn open(output: &Path) -> Result<Option<Self>> {
        if output == Path::new("-") {
            return Ok(None);
        }
        let path = beside(output, ".progress");
        let mut known = HashMap::new();
        let mut broken_end = false;
        if let Ok(file) = File::open(&path) {
            for line in BufReader::new(file).lines().map_while(Result::ok) {
                let entry: Option<Value> = serde_json::from_str(&line).ok();
                broken_end = entry.is_none();
                if let Some((key, text)) = entry
                    .as_ref()
                    .and_then(|e| Some((e["key"].as_str()?, e["text"].as_str()?)))
                {
                    known.insert(key.to_string(), text.to_string());
                }
            }
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("cannot write {}", path.display()))?;
        if broken_end {
            file.write_all(b"\n")?;
        }
        Ok(Some(Self { path, file, known }))
    }

    pub fn add(&mut self, key: &str, text: &str) -> Result<()> {
        writeln!(self.file, "{}", json!({ "key": key, "text": text }))
            .context("cannot save the progress")
    }

    pub fn remove(self) {
        drop(self.file);
        let _ = fs::remove_file(self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("noi-na-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn written(name: &str) -> String {
        let folder = folder(&name.replace('.', "-"));
        let path = folder.join(name);
        let mut writer = Writer::create(&path, false).unwrap();
        for (kind, text) in [
            (Kind::Heading(2), "หัวข้อ"),
            (Kind::Item("-".into()), "หนึ่ง"),
            (Kind::Item("-".into()), "สอง"),
            (Kind::Code, "x = 1"),
            (Kind::Row, "ก | ข"),
            (Kind::Row, "ค | ง"),
            (Kind::Paragraph, "จบ"),
        ] {
            writer.write(&Block::new(kind, ""), text).unwrap();
        }
        assert!(!path.exists());
        writer.publish().unwrap();
        assert!(Writer::create(&path, false).is_err());
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_dir_all(folder).unwrap();
        text
    }

    #[test]
    fn writes_text_and_markdown() {
        assert_eq!(
            written("a.txt"),
            "หัวข้อ\n\n- หนึ่ง\n- สอง\n\nก, ข\nค, ง\n\nจบ\n"
        );
        assert_eq!(
            written("a.md"),
            "## หัวข้อ\n\n- หนึ่ง\n- สอง\n\n```\nx = 1\n```\n\n| ก | ข |\n|---|---|\n| ค | ง |\n\nจบ\n"
        );
    }

    #[test]
    fn journal_survives_a_broken_last_line() {
        let folder = folder("journal");
        let output = folder.join("book.txt");
        let mut journal = Journal::open(&output).unwrap().unwrap();
        journal.add("a", "หนึ่ง\nสอง").unwrap();
        write!(journal.file, "{{\"key\":\"b\",\"te").unwrap();
        drop(journal);
        let mut journal = Journal::open(&output).unwrap().unwrap();
        assert_eq!(journal.known.len(), 1);
        journal.add("c", "สาม").unwrap();
        drop(journal);
        let journal = Journal::open(&output).unwrap().unwrap();
        assert_eq!(journal.known["a"], "หนึ่ง\nสอง");
        assert_eq!(journal.known["c"], "สาม");
        journal.remove();
        assert!(!folder.join("book.txt.progress").exists());
        fs::remove_dir_all(folder).unwrap();
    }
}
