use unicode_segmentation::UnicodeSegmentation;

const LIMIT: usize = 900;

fn length(text: &str) -> usize {
    text.chars().count()
}

fn cut_words(sentence: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    for word in sentence.split_inclusive(char::is_whitespace) {
        let mut word = word;
        while length(word) > LIMIT {
            let at = word
                .char_indices()
                .nth(LIMIT)
                .map_or(word.len(), |(at, _)| at);
            parts.push(word[..at].to_string());
            word = &word[at..];
        }
        let last = parts.len() - 1;
        if length(&parts[last]) + length(word) > LIMIT {
            parts.push(word.to_string());
        } else {
            parts[last].push_str(word);
        }
    }
    parts
}

pub fn split(text: &str) -> Vec<String> {
    if length(text) <= LIMIT {
        return vec![text.trim().to_string()];
    }
    let target = length(text).div_ceil(length(text).div_ceil(LIMIT)) + LIMIT / 10;
    let mut chunks = vec![String::new()];
    for sentence in text.split_sentence_bounds().flat_map(cut_words) {
        let last = chunks.len() - 1;
        if !chunks[last].is_empty() && length(&chunks[last]) + length(&sentence) > target.min(LIMIT)
        {
            chunks.push(sentence);
        } else {
            chunks[last].push_str(&sentence);
        }
    }
    chunks
        .iter()
        .map(|chunk| chunk.trim().to_string())
        .filter(|chunk| !chunk.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_whole_sentences_and_all_text() {
        let sentence = "A saga splits one long transaction into several short ones. ";
        let text = sentence.repeat(40);
        let chunks = split(&text);
        assert!(chunks.len() > 1);
        assert!(
            chunks
                .iter()
                .all(|c| length(c) <= LIMIT && c.ends_with('.'))
        );
        assert_eq!(chunks.join(" "), text.trim());
        assert_eq!(split("short"), ["short"]);
    }

    #[test]
    fn cuts_text_without_sentences() {
        let text = format!("{} {}", "word ".repeat(400), "x".repeat(2500));
        let chunks = split(&text);
        assert!(chunks.iter().all(|c| length(c) <= LIMIT));
        let compact = |t: &str| t.split_whitespace().collect::<String>();
        assert_eq!(compact(&chunks.concat()), compact(&text));
    }
}
