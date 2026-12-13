use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub fn wrap(words: &[String], width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut used = 0;
    for word in words {
        let size = word.width();
        if used + size <= width {
            append(&mut lines, word);
            used += size;
            continue;
        }
        if word.trim().is_empty() {
            continue;
        }
        if size <= width {
            lines.push(word.clone());
            used = size;
            continue;
        }
        for cluster in word.graphemes(true) {
            if used + cluster.width() > width && used > 0 {
                lines.push(String::new());
                used = 0;
            }
            append(&mut lines, cluster);
            used += cluster.width();
        }
    }
    lines.retain(|line| !line.trim().is_empty());
    lines
}

fn append(lines: &mut [String], text: &str) {
    if let Some(line) = lines.last_mut() {
        line.push_str(text);
    }
}

pub fn shorten(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_string();
    }
    let mut kept = String::new();
    let mut used = 1;
    for cluster in text.graphemes(true) {
        used += cluster.width();
        if used > width {
            break;
        }
        kept.push_str(cluster);
    }
    kept + "…"
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthChar;

    #[test]
    fn keeps_words_and_marks_together() {
        let words: Vec<String> = ["ผู้เฒ่า", "ที่", "นั่ง", " ", "ล้อมวง"].map(String::from).to_vec();
        let lines = wrap(&words, 8);
        assert_eq!(lines, ["ผู้เฒ่าที่นั่ง ", "ล้อมวง"]);
        for width in 1..12 {
            for line in wrap(&words, width) {
                assert!(line.width() <= width.max(2));
                let first = line.chars().next().unwrap();
                assert!(first.width() != Some(0), "{line} starts with a loose mark");
            }
        }
    }

    #[test]
    fn shortens_at_whole_characters() {
        assert_eq!(shorten("น้ำใจ", 10), "น้ำใจ");
        assert!(shorten("ที่นี่ที่นั่น", 4).ends_with('…'));
        assert!(shorten("ที่นี่ที่นั่น", 4).width() <= 4);
    }
}
