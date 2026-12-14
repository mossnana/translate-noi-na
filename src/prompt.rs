use crate::terms::Wanted;

pub const SOURCE_LABEL: &str = "Source Text:";

fn plain(text: &str) -> String {
    text.replace("<|", "< |")
}

pub fn translate(text: &str, terms: &[Wanted], table: bool, missing: &[String]) -> String {
    let mut rules: Vec<String> = terms
        .iter()
        .map(|term| {
            format!(
                "Translate \"{}\" as \"{}\".",
                plain(&term.found),
                plain(&term.target)
            )
        })
        .collect();
    if table {
        rules.push("This is a table row. Keep every | separator.".to_string());
    }
    rules.push(
        "Use natural, easy to understand Thai for a textbook. Do not translate word for word."
            .to_string(),
    );
    if !missing.is_empty() {
        let words: Vec<String> = missing.iter().map(|word| plain(word)).collect();
        rules.push(format!(
            "The translation must contain these exact words: {}. Never replace them with other words.",
            words.join(", ")
        ));
    }
    let rules: String = rules
        .iter()
        .enumerate()
        .map(|(at, rule)| format!("{}. {rule}\n", at + 1))
        .collect();
    format!(
        "<|im_start|>user\nTranslate the following English text into Thai, strictly following the rules below and return only the translated text.\nRules:\n{rules}{SOURCE_LABEL}\n{}<|im_end|>\n<|im_start|>assistant\n",
        plain(text)
    )
}

pub fn to_english(text: &str) -> String {
    format!(
        "<|im_start|>user\nTranslate the following Thai text into English, strictly following the rules below and return only the translated text.\nRules:\n1. Use natural, fluent English. Do not translate word for word.\n2. Keep English words, names, code and numbers exactly as they are.\n3. Keep the line breaks.\n{SOURCE_LABEL}\n{}<|im_end|>\n<|im_start|>assistant\n",
        plain(text)
    )
}

pub fn reading(word: &str) -> String {
    format!(
        "<|im_start|>user\nWrite how the English term \"{word}\" is pronounced, using Thai letters only. Examples: database = ดาต้าเบส, server = เซิร์ฟเวอร์, framework = เฟรมเวิร์ก. Return only the Thai transliteration of \"{word}\".<|im_end|>\n<|im_start|>assistant\n"
    )
}
