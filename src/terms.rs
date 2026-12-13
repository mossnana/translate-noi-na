use crate::block::{Block, Kind};
use anyhow::{Result, bail};
use regex::{Regex, RegexBuilder};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

static GLOSSARY: &str = include_str!("../assets/terms.txt");
const TECHNICAL_TERMS: usize = 8;
const REPEATED_PHRASE: usize = 3;
const REPEATED_NAME: usize = 2;

const NOT_NAMES: &[&str] = &[
    "appendix",
    "april",
    "august",
    "chapter",
    "december",
    "english",
    "equation",
    "example",
    "exercise",
    "february",
    "figure",
    "friday",
    "january",
    "july",
    "june",
    "listing",
    "march",
    "may",
    "monday",
    "mr",
    "mrs",
    "ms",
    "dr",
    "november",
    "october",
    "page",
    "part",
    "saturday",
    "section",
    "september",
    "step",
    "sunday",
    "table",
    "thursday",
    "tuesday",
    "wednesday",
    "ok",
    "yes",
    "no",
    "oh",
];

const FILLERS: &[&str] = &[
    "a", "about", "all", "an", "and", "any", "are", "as", "at", "by", "each", "every", "for",
    "from", "how", "if", "in", "into", "is", "it", "no", "not", "of", "on", "one", "or", "our",
    "that", "the", "their", "these", "this", "three", "to", "two", "versus", "what", "when",
    "which", "why", "with", "you", "your",
];

static NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([\w,;)’'] )([A-Z][a-z]+(?: [A-Z][a-z]+)*)\b").unwrap());
static ACRONYM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z][A-Z0-9]*[A-Z][A-Z0-9]*\b").unwrap());
static IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:[a-z]+(?:[A-Z][a-z0-9]+)+|(?:[A-Z][a-z0-9]+){2,}|[a-z]+[A-Z]{2,}|\w+_\w+|[a-z]{2,}(?:\.[a-z]{2,})+)\b")
        .unwrap()
});
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z]+").unwrap());

#[derive(Clone, Debug, PartialEq)]
pub struct Term {
    pub word: String,
    pub thai: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub found: String,
    pub target: String,
}

pub struct Terms {
    list: Vec<Term>,
    exact: Option<Regex>,
    loose: Option<Regex>,
    thai: HashMap<String, String>,
}

fn pattern(words: &[&str], any_case: bool) -> Result<Option<Regex>> {
    if words.is_empty() {
        return Ok(None);
    }
    let mut words: Vec<String> = words.iter().map(|w| regex::escape(w)).collect();
    words.sort_by_key(|word| std::cmp::Reverse(word.len()));
    words.dedup();
    let source = format!(r"(?:^|[^\w-])((?:{})(?:s|es)?)(?:$|[^\w])", words.join("|"));
    Ok(Some(
        RegexBuilder::new(&source)
            .case_insensitive(any_case)
            .size_limit(1 << 28)
            .build()?,
    ))
}

fn matches<'a>(pattern: &'a Regex, text: &'a str) -> impl Iterator<Item = &'a str> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let found = pattern.captures_at(text, at)?.get(1)?;
        at = found.end();
        Some(found.as_str())
    })
}

fn has_filler(text: &str) -> bool {
    text.split(' ').any(|word| FILLERS.contains(&word))
}

fn lowercase(word: &str) -> bool {
    !word.contains(char::is_uppercase)
}

pub fn parse(text: &str) -> Result<Vec<Term>> {
    let mut terms = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        let (word, thai) = match line.split_once('=') {
            Some((word, thai)) => (word.trim(), Some(thai.trim())),
            None => (line, None),
        };
        if word.is_empty() || thai.is_some_and(str::is_empty) {
            bail!("expected term or term=Thai translation, found: {line}");
        }
        terms.push(Term {
            word: word.to_string(),
            thai: thai.map(str::to_string),
        });
    }
    Ok(terms)
}

pub fn detect(blocks: &[Block]) -> Result<Vec<Term>> {
    let blocks: Vec<&Block> = blocks.iter().filter(|b| b.translatable()).collect();
    let text: String = blocks
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mut lower_words: HashMap<&str, usize> = HashMap::new();
    for word in WORD
        .find_iter(&text)
        .map(|w| w.as_str())
        .filter(|w| lowercase(w))
    {
        *lower_words.entry(word).or_default() += 1;
    }
    let mut counts: HashMap<String, usize> = HashMap::new();

    let clear: Vec<&str> = GLOSSARY.lines().filter(|l| !l.starts_with('~')).collect();
    let mut known: HashMap<String, usize> = HashMap::new();
    let mut count_known = |words: &[&str]| -> Result<usize> {
        for any_case in [true, false] {
            let group: Vec<&str> = words
                .iter()
                .copied()
                .filter(|word| lowercase(word) == any_case)
                .collect();
            if let Some(pattern) = pattern(&group, any_case)? {
                for found in matches(&pattern, &text) {
                    let base = group
                        .iter()
                        .filter(|word| found.to_lowercase().starts_with(&word.to_lowercase()))
                        .max_by_key(|word| word.len());
                    if let Some(base) = base {
                        *known.entry(base.to_string()).or_default() += 1;
                    }
                }
            }
        }
        Ok(known.len())
    };
    if count_known(&clear)? >= TECHNICAL_TERMS {
        let vague: Vec<&str> = GLOSSARY
            .lines()
            .filter_map(|l| l.strip_prefix('~'))
            .collect();
        count_known(&vague)?;
    }
    counts.extend(known);

    let prose: String = blocks
        .iter()
        .filter(|block| matches!(block.kind, Kind::Paragraph | Kind::Item(_)))
        .map(|block| block.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mut names: HashMap<&str, usize> = HashMap::new();
    for found in NAME.captures_iter(&prose) {
        let name = found.get(2).map_or("", |name| name.as_str());
        let lower = name.to_lowercase();
        let words: Vec<&str> = lower.split(' ').collect();
        let ordinary = NOT_NAMES.contains(&words[0]) || lower_words.contains_key(words[0]);
        if !ordinary && !has_filler(&lower) {
            *names.entry(name).or_default() += 1;
        }
    }
    names.retain(|_, count| *count >= REPEATED_NAME);
    counts.extend(
        names
            .into_iter()
            .map(|(name, count)| (name.to_string(), count)),
    );
    for found in ACRONYM.find_iter(&prose).map(|f| f.as_str()) {
        let lower = found.to_lowercase();
        if !NOT_NAMES.contains(&lower.as_str()) && !lower_words.contains_key(lower.as_str()) {
            *counts.entry(found.to_string()).or_default() += 1;
        }
    }
    for found in IDENTIFIER.find_iter(&prose) {
        *counts.entry(found.as_str().to_string()).or_default() += 1;
    }
    let phrases: HashSet<String> = blocks
        .iter()
        .flat_map(|block| &block.phrases)
        .map(|phrase| phrase.trim().to_lowercase())
        .filter(|phrase| {
            (2..=3).contains(&phrase.split(' ').count())
                && !has_filler(phrase)
                && phrase
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == ' ' || c == '-')
        })
        .collect();
    let lower_text = text.to_lowercase();
    for phrase in phrases {
        let count = lower_text
            .match_indices(&phrase)
            .filter(|(at, _)| !lower_text[..*at].ends_with(char::is_alphanumeric))
            .count();
        if count >= REPEATED_PHRASE {
            counts.entry(phrase).or_insert(count);
        }
    }
    let mut found: Vec<(String, usize)> = counts.into_iter().collect();
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(found
        .into_iter()
        .map(|(word, _)| Term { word, thai: None })
        .collect())
}

impl Terms {
    pub fn new(list: Vec<Term>) -> Result<Self> {
        let group = |any_case: bool| -> Vec<&str> {
            list.iter()
                .map(|term| term.word.as_str())
                .filter(|word| lowercase(word) == any_case)
                .collect()
        };
        Ok(Self {
            exact: pattern(&group(false), false)?,
            loose: pattern(&group(true), true)?,
            thai: list
                .iter()
                .filter_map(|term| Some((term.word.to_lowercase(), term.thai.clone()?)))
                .collect(),
            list,
        })
    }

    pub fn list(&self) -> &[Term] {
        &self.list
    }

    fn translation(&self, found: &str) -> Option<&String> {
        let lower = found.to_lowercase();
        self.thai
            .get(&lower)
            .or_else(|| self.thai.get(lower.strip_suffix('s')?))
            .or_else(|| self.thai.get(lower.strip_suffix("es")?))
    }

    pub fn wanted(&self, text: &str, codes: &[String]) -> Vec<Wanted> {
        let mut wanted: Vec<Wanted> = Vec::new();
        let mut add = |found: &str, target: &str| {
            let known = |w: &Wanted| w.found.eq_ignore_ascii_case(found);
            if !wanted.iter().any(known) {
                wanted.push(Wanted {
                    found: found.to_string(),
                    target: target.to_string(),
                });
            }
        };
        for code in codes.iter().filter(|code| text.contains(code.as_str())) {
            add(code, code);
        }
        for pattern in [&self.exact, &self.loose].into_iter().flatten() {
            for found in matches(pattern, text) {
                add(found, self.translation(found).map_or(found, String::as_str));
            }
        }
        let whole = wanted.clone();
        wanted.retain(|term| {
            !whole.iter().any(|other| {
                other.found.len() > term.found.len()
                    && other
                        .found
                        .to_lowercase()
                        .contains(&term.found.to_lowercase())
                    && text
                        .to_lowercase()
                        .matches(&term.found.to_lowercase())
                        .count()
                        <= text
                            .to_lowercase()
                            .matches(&other.found.to_lowercase())
                            .count()
            })
        });
        wanted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(terms: &[Term]) -> Vec<&str> {
        terms.iter().map(|t| t.word.as_str()).collect()
    }

    #[test]
    fn finds_names_acronyms_and_identifiers() {
        let mut block = Block::new(
            Kind::Paragraph,
            "Then Addison opened the ADR and called getUserName. The fitness gate matters. As Addison said, see Figure 3. A fitness gate helps; every fitness gate does.",
        );
        block.phrases = vec!["fitness gate".into()];
        let terms = detect(&[block]).unwrap();
        let words = words(&terms);
        for expected in ["Addison", "ADR", "getUserName", "fitness gate"] {
            assert!(words.contains(&expected), "{expected} not in {words:?}");
        }
        assert!(!words.contains(&"Figure"));
    }

    #[test]
    fn uses_ambiguous_terms_only_in_technical_text() {
        let plain = Block::new(Kind::Paragraph, "The service at this table was slow.");
        assert!(detect(std::slice::from_ref(&plain)).unwrap().is_empty());
        let technical = Block::new(
            Kind::Paragraph,
            "A microservice uses a database, cache, mutex, thread, latency, middleware and proxy.",
        );
        let found = detect(&[plain, technical]).unwrap();
        assert!(words(&found).contains(&"service"));
    }

    #[test]
    fn matches_longest_terms_with_plurals_and_translations() {
        let list = parse("thread=เธรด\nthread pool\ncache\nGo\n").unwrap();
        let terms = Terms::new(list).unwrap();
        let wanted = terms.wanted(
            "Two threads share one Thread pool; go and cache x.y",
            &["x.y".into()],
        );
        let pairs: Vec<(&str, &str)> = wanted
            .iter()
            .map(|w| (w.found.as_str(), w.target.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("x.y", "x.y"),
                ("threads", "เธรด"),
                ("Thread pool", "Thread pool"),
                ("cache", "cache"),
            ]
        );
        assert!(parse("=x").is_err());
    }
}
