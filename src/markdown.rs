use crate::block::{Block, Kind};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

#[derive(Default)]
struct Reader {
    blocks: Vec<Block>,
    text: String,
    codes: Vec<String>,
    phrases: Vec<String>,
    emphasis: Option<usize>,
    lists: Vec<Option<u64>>,
    marker: Option<String>,
    cells: Vec<String>,
    hidden: usize,
}

impl Reader {
    fn finish(&mut self, kind: Kind) {
        let text = std::mem::take(&mut self.text);
        let text = if kind == Kind::Code {
            text.trim_end().to_string()
        } else {
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        if !text.is_empty() {
            self.blocks.push(Block {
                kind,
                text,
                codes: std::mem::take(&mut self.codes),
                phrases: std::mem::take(&mut self.phrases),
            });
        }
    }

    fn finish_paragraph(&mut self) {
        if self.text.trim().is_empty() {
            return;
        }
        let kind = self.marker.take().map_or(Kind::Paragraph, Kind::Item);
        self.finish(kind);
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::List(first) => {
                self.finish_paragraph();
                self.lists.push(first);
            }
            Tag::Item => {
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}.", *number - 1)
                    }
                    _ => "-".to_string(),
                });
            }
            Tag::CodeBlock(_) => self.finish_paragraph(),
            Tag::Emphasis | Tag::Strong => self.emphasis = Some(self.text.len()),
            Tag::Image { .. } | Tag::HtmlBlock | Tag::MetadataBlock(_) => self.hidden += 1,
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Heading(level) => self.finish(Kind::Heading(level as usize)),
            TagEnd::Paragraph | TagEnd::Item => self.finish_paragraph(),
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::CodeBlock => self.finish(Kind::Code),
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.text).replace('|', "/");
                self.cells.push(cell.trim().to_string());
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                self.text = std::mem::take(&mut self.cells).join(" | ");
                self.finish(Kind::Row);
            }
            TagEnd::Emphasis | TagEnd::Strong => {
                if let Some(start) = self.emphasis.take() {
                    self.phrases.push(self.text[start..].to_string());
                }
            }
            TagEnd::Image | TagEnd::HtmlBlock | TagEnd::MetadataBlock(_) => self.hidden -= 1,
            _ => {}
        }
    }
}

pub fn parse(source: &str) -> Vec<Block> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_MATH | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut reader = Reader::default();
    for event in Parser::new_ext(source, options) {
        match event {
            Event::Start(tag) => reader.start(tag),
            Event::End(tag) => reader.end(tag),
            _ if reader.hidden > 0 => {}
            Event::Text(text) | Event::InlineMath(text) => reader.text.push_str(&text),
            Event::Code(code) => {
                reader.text.push_str(&code);
                reader.codes.push(code.to_string());
            }
            Event::DisplayMath(math) => {
                reader.finish_paragraph();
                reader.text.push_str(&math);
                reader.finish(Kind::Formula);
            }
            Event::SoftBreak | Event::HardBreak => reader.text.push(' '),
            _ => {}
        }
    }
    reader.finish_paragraph();
    reader.blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_block_kind() {
        let source = "# Title\n\nA `heap` is\nnot a **stack frame**.\n\n- one\n- two\n\n3. three\n4. four\n\n```go\nfunc main() {\n}\n```\n\n| a | b |\n|---|---|\n| c | d |\n\n$$x^2$$\n\n![hidden](a.png)\n";
        let blocks = parse(source);
        let seen: Vec<(Kind, &str)> = blocks
            .iter()
            .map(|b| (b.kind.clone(), b.text.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (Kind::Heading(1), "Title"),
                (Kind::Paragraph, "A heap is not a stack frame."),
                (Kind::Item("-".into()), "one"),
                (Kind::Item("-".into()), "two"),
                (Kind::Item("3.".into()), "three"),
                (Kind::Item("4.".into()), "four"),
                (Kind::Code, "func main() {\n}"),
                (Kind::Row, "a | b"),
                (Kind::Row, "c | d"),
                (Kind::Formula, "x^2"),
            ]
        );
        assert_eq!(blocks[1].codes, ["heap"]);
        assert_eq!(blocks[1].phrases, ["stack frame"]);
    }

    #[test]
    fn keeps_nested_lists_apart() {
        let blocks = parse("- outer\n  - inner\n- next\n");
        let texts: Vec<&str> = blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts, ["outer", "inner", "next"]);
    }
}
