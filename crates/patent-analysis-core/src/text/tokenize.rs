use std::collections::HashSet;

use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use crate::errors::AnalysisContractError;

pub(super) const MAX_DOCUMENT_TOKENS: usize = 8_192;
const MAX_TOKEN_CHARS: usize = 256;
pub(super) const LIMIT: AnalysisContractError =
    AnalysisContractError("text analysis exceeds published limits");

static DEFAULT_WORDS: &[&str] = &[
    "about",
    "across",
    "after",
    "also",
    "among",
    "and",
    "are",
    "associated",
    "before",
    "between",
    "both",
    "can",
    "claim",
    "claims",
    "comprise",
    "comprises",
    "comprising",
    "could",
    "description",
    "each",
    "embodiment",
    "embodiments",
    "example",
    "examples",
    "for",
    "from",
    "further",
    "has",
    "have",
    "into",
    "invention",
    "may",
    "more",
    "other",
    "patent",
    "said",
    "such",
    "than",
    "that",
    "the",
    "their",
    "them",
    "then",
    "there",
    "thereof",
    "these",
    "this",
    "those",
    "through",
    "thus",
    "under",
    "upon",
    "use",
    "used",
    "using",
    "was",
    "were",
    "where",
    "wherein",
    "which",
    "while",
    "will",
    "with",
    "within",
    "without",
    "本発明",
    "実施形態",
    "実施例",
    "比較例",
    "課題",
    "解決手段",
    "作用効果",
    "発明",
    "装置",
    "方法",
    "手段",
    "構成",
    "前記",
    "当該",
    "該当",
    "場合",
    "以下",
    "以上",
    "一例",
    "図面",
    "請求項",
    "要約",
    "従来技術",
    "特許文献",
    "説明",
    "具体例",
    "システム",
    "ユニット",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Latin,
    Katakana,
    Kanji,
}

fn kind(ch: char) -> Option<Kind> {
    Some(if ch.is_ascii_alphanumeric() {
        Kind::Latin
    } else if matches!(ch, '\u{30a1}'..='\u{30fa}' | '\u{30fc}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{1b000}' | '\u{1b164}'..='\u{1b167}')
    {
        Kind::Katakana
    } else if matches!(ch, '\u{3005}' | '\u{3007}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{2fa1f}' | '\u{30000}'..='\u{323af}')
    {
        Kind::Kanji
    } else {
        return None;
    })
}

fn normalized(value: &str) -> String {
    crate::unicode16::trim(value)
        .nfkc()
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

pub(super) struct Tokenizer {
    bigrams: bool,
    stop: HashSet<String>,
    keep: HashSet<String>,
}

impl Tokenizer {
    pub fn new(params: &Value) -> Self {
        let words = |field: &str| {
            params[field]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(normalized)
                .collect::<HashSet<_>>()
        };
        let mut stop = words("extra_stopwords");
        if params["use_default_stopwords"].as_bool().unwrap_or(true) {
            stop.extend(DEFAULT_WORDS.iter().map(|word| (*word).to_owned()));
        }
        Self {
            bigrams: params["include_kanji_bigrams"] == true,
            stop,
            keep: words("keep_words"),
        }
    }

    pub fn scan(
        &self,
        value: &str,
        count: &mut usize,
        mut accept: impl FnMut(&str) -> Result<(), AnalysisContractError>,
    ) -> Result<(), AnalysisContractError> {
        let mut input = value.nfkc().map(|ch| ch.to_ascii_lowercase()).peekable();
        let mut buffer = String::new();
        let mut scalars = Vec::new();
        while let Some(first) = input.next() {
            let Some(script) = kind(first) else { continue };
            buffer.clear();
            scalars.clear();
            buffer.push(first);
            scalars.push(first);
            while let Some(&next) = input.peek() {
                if kind(next) == Some(script) {
                    input.next();
                    buffer.push(next);
                    scalars.push(next);
                } else if script == Kind::Latin && next == '-' {
                    input.next();
                    let Some(&alphanumeric) = input.peek().filter(|ch| ch.is_ascii_alphanumeric())
                    else {
                        break;
                    };
                    input.next();
                    buffer.push('-');
                    buffer.push(alphanumeric);
                    scalars.extend(['-', alphanumeric]);
                } else {
                    break;
                }
                if scalars.len() > MAX_TOKEN_CHARS {
                    return Err(LIMIT);
                }
            }
            if scalars.len() < 2
                || match script {
                    Kind::Latin => !buffer.bytes().any(|byte| byte.is_ascii_alphabetic()),
                    Kind::Katakana => scalars.iter().all(|ch| *ch == 'ー'),
                    Kind::Kanji => false,
                }
            {
                continue;
            }
            self.emit(&buffer, count, &mut accept)?;
            if script == Kind::Kanji && self.bigrams && scalars.len() >= 4 {
                for pair in scalars.windows(2) {
                    buffer.clear();
                    buffer.extend(pair);
                    self.emit(&buffer, count, &mut accept)?;
                }
            }
        }
        Ok(())
    }

    fn emit(
        &self,
        term: &str,
        count: &mut usize,
        output: &mut impl FnMut(&str) -> Result<(), AnalysisContractError>,
    ) -> Result<(), AnalysisContractError> {
        *count += 1;
        if *count > MAX_DOCUMENT_TOKENS {
            return Err(LIMIT);
        }
        if self.keep.contains(term) || !self.stop.contains(term) {
            output(term)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn terms(params: Value, value: &str) -> Vec<String> {
        let mut terms = Vec::new();
        Tokenizer::new(&params)
            .scan(value, &mut 0, |word| {
                terms.push(word.to_owned());
                Ok(())
            })
            .unwrap();
        terms
    }

    #[test]
    fn boundaries_preserve_scientific_terms_and_unicode_word_runs() {
        assert_eq!(
            terms(
                json!({}),
                "ＣＯ２、H2O ISO9001 ５Ｇ Li-ion Li--ion 12-3 123 X センサーと熱交換器"
            ),
            [
                "co2",
                "h2o",
                "iso9001",
                "5g",
                "li-ion",
                "li",
                "ion",
                "センサー",
                "熱交換器"
            ]
        );
        assert_eq!(
            terms(json!({"include_kanji_bigrams":true}), "電子回路と金属"),
            ["電子回路", "電子", "子回", "回路", "金属"]
        );
        assert_eq!(
            terms(
                json!({"include_kanji_bigrams":true}),
                "半導体・超電導体・カタカナ"
            ),
            ["半導体", "超電導体", "超電", "電導", "導体", "カタカナ"]
        );
    }

    #[test]
    fn dictionary_overrides_and_budgets_are_checked_before_filtering() {
        assert_eq!(
            terms(
                json!({"extra_stopwords":[" LASER "],"keep_words":["ＷＨＥＲＥＩＮ","本発明"]}),
                "wherein laser invention comprising embodiment 本発明の課題を解決手段とする装置の方法"
            ),
            ["wherein", "本発明"]
        );
        assert_eq!(
            terms(json!({"use_default_stopwords":false}), "comprising 方法"),
            ["comprising", "方法"]
        );
        let tokenizer = Tokenizer::new(&json!({}));
        assert_eq!(
            tokenizer.scan(
                &"invention ".repeat(MAX_DOCUMENT_TOKENS + 1),
                &mut 0,
                |_| Ok(())
            ),
            Err(LIMIT)
        );
        assert_eq!(
            tokenizer.scan(&"a".repeat(MAX_TOKEN_CHARS + 1), &mut 0, |_| Ok(())),
            Err(LIMIT)
        );
    }
}
