use crate::check::is_thai;
use crate::engine::{Lanes, Request, answer_all};
use crate::prompt;
use anyhow::Result;
use regex::Regex;
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

static READINGS: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    include_str!("../assets/readings.txt")
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect()
});
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z]+(?:-[A-Za-z]+)*").unwrap());
static PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Z]+[a-z]*|[a-z]+").unwrap());

#[derive(Debug, Default)]
pub struct Readings {
    pub known: BTreeMap<String, String>,
    pub unknown: Vec<String>,
}

fn look_up(word: &str) -> Option<&'static str> {
    let lower = word.to_lowercase();
    let mut forms = vec![lower.clone()];
    if let Some(stem) = lower.strip_suffix("ies") {
        forms.push(format!("{stem}y"));
    }
    if let Some(stem) = lower.strip_suffix("es") {
        forms.push(stem.to_string());
    }
    if let Some(stem) = lower.strip_suffix('s') {
        forms.push(stem.to_string());
    }
    forms
        .iter()
        .find_map(|form| READINGS.get(form.as_str()).copied())
}

fn acronym(word: &str) -> bool {
    !word
        .strip_suffix('s')
        .unwrap_or(word)
        .contains(char::is_lowercase)
}

fn compose(word: &str) -> Option<String> {
    if let Some(reading) = look_up(word) {
        return Some(reading.to_string());
    }
    let parts: Vec<&str> = PART.find_iter(word).map(|part| part.as_str()).collect();
    if parts.len() < 2 {
        return None;
    }
    parts
        .iter()
        .map(|part| look_up(part))
        .collect::<Option<Vec<_>>>()
        .map(|readings| readings.concat())
}

pub fn collect(text: &str) -> Readings {
    let mut readings = Readings::default();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for word in WORD.find_iter(text).map(|word| word.as_str()) {
        if word.len() < 2 || acronym(word) {
            continue;
        }
        let pieces: Vec<&str> = if compose(word).is_some() {
            vec![word]
        } else {
            word.split('-')
                .filter(|w| w.len() > 1 && !acronym(w))
                .collect()
        };
        for piece in pieces {
            match compose(piece) {
                Some(reading) => {
                    readings.known.insert(piece.to_lowercase(), reading);
                }
                None => *seen.entry(piece.to_lowercase()).or_default() += 1,
            }
        }
    }
    let mut unknown: Vec<(String, usize)> = seen.into_iter().collect();
    unknown.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    readings.unknown = unknown.into_iter().map(|(word, _)| word).collect();
    readings
}

fn usable(answer: &str) -> Option<String> {
    let reading: String = answer
        .chars()
        .filter(|c| !c.is_whitespace() && !"-.\"'“”".contains(*c))
        .collect();
    let length = reading.chars().count();
    (length > 1 && length < 40 && reading.chars().all(is_thai)).then_some(reading)
}

pub fn guess(lanes: &mut dyn Lanes, words: &[String]) -> Result<Vec<(String, String)>> {
    let requests: Vec<Request> = words
        .iter()
        .map(|word| Request {
            prompt: prompt::reading(word),
            limit: 48,
            penalty: 1.0,
        })
        .collect();
    let answers = answer_all(lanes, &requests)?;
    Ok(words
        .iter()
        .zip(answers)
        .filter_map(|(word, answer)| Some((word.clone(), usable(&answer.text)?)))
        .collect())
}

pub fn render(known: &BTreeMap<String, String>, guessed: &[(String, String)]) -> String {
    known
        .iter()
        .chain(guessed.iter().map(|(word, reading)| (word, reading)))
        .map(|(word, reading)| format!("{word}={reading}\n"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_readings_are_thai_and_unique() {
        let lines: Vec<&str> = include_str!("../assets/readings.txt").lines().collect();
        assert_eq!(lines.len(), READINGS.len());
        for (word, reading) in READINGS.iter() {
            assert!(reading.chars().all(is_thai), "{word}={reading}");
            assert_eq!(*word, word.to_lowercase());
        }
    }

    #[test]
    fn every_builtin_term_can_be_read() {
        for term in include_str!("../assets/terms.txt").lines() {
            let found = collect(term.trim_start_matches('~'));
            assert!(found.unknown.is_empty(), "{:?}", found.unknown);
        }
    }

    #[test]
    fn splits_known_and_unknown_words() {
        let found =
            collect("ใช้ Microservices กับ userService และ API ของ Addison ที่ Addison ทำ trade-offs");
        assert_eq!(found.unknown, ["addison"]);
        assert_eq!(found.known["microservices"], "ไมโครเซอร์วิส");
        assert_eq!(found.known["userservice"], "ยูสเซอร์เซอร์วิส");
        assert_eq!(found.known["trade-offs"], "เทรดออฟ");
        assert!(!found.known.contains_key("api"));
    }

    #[test]
    fn rejects_unusable_guesses() {
        assert_eq!(usable(" แอดดิสัน ").as_deref(), Some("แอดดิสัน"));
        assert_eq!(usable("ออสเตน-บี").as_deref(), Some("ออสเตนบี"));
        assert!(usable("Addison").is_none());
        assert!(usable("ก".repeat(60).as_str()).is_none());
    }
}
