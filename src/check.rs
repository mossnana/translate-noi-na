use crate::prompt::SOURCE_LABEL;
use crate::terms::Wanted;
use regex::Regex;
use std::fmt;
use std::sync::LazyLock;

static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d[\d,.]*\d").unwrap());

#[derive(Clone, Debug, PartialEq)]
pub enum Issue {
    CutOff,
    NotThai,
    WrongScript,
    Repeats,
    Echo,
    Length,
    Columns,
    Term(String),
    Number(String),
}

impl Issue {
    pub fn critical(&self) -> bool {
        !matches!(self, Self::Term(_) | Self::Number(_))
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::CutOff => f.write_str("the translation was cut off"),
            Self::NotThai => f.write_str("the result is not Thai"),
            Self::WrongScript => f.write_str("the result mixes in another script"),
            Self::Repeats => f.write_str("the result repeats itself"),
            Self::Echo => f.write_str("the result repeats the instructions"),
            Self::Length => f.write_str("the result has an unlikely length"),
            Self::Columns => f.write_str("the table columns changed"),
            Self::Term(term) => write!(f, "\"{term}\" was not kept"),
            Self::Number(number) => write!(f, "the number {number} is missing"),
        }
    }
}

pub fn is_thai(c: char) -> bool {
    ('\u{e01}'..='\u{e5b}').contains(&c)
}

fn foreign(c: char) -> bool {
    matches!(c, '\u{400}'..='\u{52f}' | '\u{600}'..='\u{6ff}' | '\u{e80}'..='\u{eff}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')
}

pub fn repeats(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    (2..=60).any(|period| {
        let mut run = 0;
        (period..chars.len()).any(|at| {
            run = if chars[at] == chars[at - period] {
                run + 1
            } else {
                0
            };
            run >= 40.max(period * 3)
        })
    })
}

fn digits(text: &str) -> String {
    text.chars()
        .filter(|c| *c != ',')
        .map(|c| match c {
            '๐'..='๙' => (b'0' + (c as u32 - '๐' as u32) as u8) as char,
            _ => c,
        })
        .collect()
}

fn other_words(source: &str, wanted: &[Wanted]) -> usize {
    let mut rest = source.to_lowercase();
    for term in wanted {
        rest = rest.replace(&term.found.to_lowercase(), " ");
    }
    rest.split(|c: char| !c.is_alphabetic())
        .filter(|word| word.chars().count() > 2)
        .count()
}

pub fn only_kept_terms(source: &str, wanted: &[Wanted]) -> bool {
    !wanted.is_empty()
        && wanted.iter().all(|term| term.found == term.target)
        && other_words(source, wanted) == 0
}

pub fn inspect(source: &str, wanted: &[Wanted], result: &str, complete: bool) -> Vec<Issue> {
    let mut issues = Vec::new();
    if !complete {
        issues.push(Issue::CutOff);
    }
    let words = other_words(source, wanted);
    let thai = result.chars().filter(|c| is_thai(*c)).count();
    if result.is_empty() || thai < words * 2 && words > 2 {
        issues.push(Issue::NotThai);
    }
    if result.chars().any(foreign) && !source.chars().any(foreign) {
        issues.push(Issue::WrongScript);
    }
    if repeats(result) && !repeats(source) {
        issues.push(Issue::Repeats);
    }
    if result.contains(SOURCE_LABEL) && !source.contains(SOURCE_LABEL) {
        issues.push(Issue::Echo);
    }
    let (before, after) = (source.chars().count(), result.chars().count());
    if before > 80 && (after * 10 < before * 3 || after > before * 3) {
        issues.push(Issue::Length);
    }
    if source.contains(" | ") && source.matches('|').count() != result.matches('|').count() {
        issues.push(Issue::Columns);
    }
    let lower = result.to_lowercase();
    issues.extend(
        wanted
            .iter()
            .filter(|term| {
                let target = term.target.to_lowercase();
                !lower.contains(&target)
                    && !target
                        .strip_suffix('s')
                        .is_some_and(|one| lower.contains(one))
            })
            .map(|term| Issue::Term(term.found.clone())),
    );
    let written = digits(result);
    issues.extend(
        NUMBER
            .find_iter(source)
            .map(|number| digits(number.as_str()))
            .filter(|number| !written.contains(number))
            .map(Issue::Number),
    );
    issues
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(word: &str) -> Vec<Wanted> {
        vec![Wanted {
            found: word.to_string(),
            target: word.to_string(),
        }]
    }

    #[test]
    fn accepts_a_good_translation() {
        let source = "The caches hold 1,500 items for every user of the system.";
        let result = "cache เก็บข้อมูลไว้ 1500 รายการสำหรับผู้ใช้ทุกคนในระบบ";
        assert!(inspect(source, &wanted("caches"), result, true).is_empty());
        assert!(inspect("Kubernetes", &wanted("Kubernetes"), "Kubernetes", true).is_empty());
    }

    #[test]
    fn recognises_passages_without_work() {
        assert!(only_kept_terms("Coupling", &wanted("Coupling")));
        assert!(!only_kept_terms("The cache", &wanted("cache")));
        assert!(!only_kept_terms("Hello", &[]));
    }

    #[test]
    fn reports_each_problem() {
        let source = "The cache holds 1,500 items for every user of the system and more.";
        let find = |result: &str, complete| inspect(source, &wanted("cache"), result, complete);
        assert!(find("แคชเก็บ 1500 รายการ", true).contains(&Issue::Term("cache".into())));
        assert!(find("cache เก็บข้อมูล", true).contains(&Issue::Number("1500".into())));
        assert!(find(source, true).contains(&Issue::NotThai));
        assert!(find("cache เก็บ 1500 项目 รายการ", true).contains(&Issue::WrongScript));
        assert!(find(&"cache เก็บข้อมูล ".repeat(9), true).contains(&Issue::Repeats));
        assert!(find("cache เก็บ", false).contains(&Issue::CutOff));
        assert!(inspect("a | b", &[], "ก ข", true).contains(&Issue::Columns));
        let echo = "Thai: ผู้ใช้, คำสั่ง, Source Text: cache เก็บ 1500 รายการ";
        assert!(find(echo, true).contains(&Issue::Echo));
        assert!(Issue::Echo.critical());
        let labelled = format!("Source Text: {source}");
        assert!(!inspect(&labelled, &[], echo, true).contains(&Issue::Echo));
    }
}
