use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::unicode16::py_isspace;

const JP: &str = r"(?:株式会社|\(株\)|有限会社|\(有\)|合同会社|\(同\)|合資会社|合名会社)";
const EN: &str = r"(?:CO\.? *,? *LTD\.?|CORPORAT[Iİı]ON|CORP\.?|[Iİı]NCORPORATED|[Iİı]NC\.?|L[Iİı]M[Iİı]TED|LTD\.?|LLC|GMBH|K\.? *K\.?|KK)";

static LEGAL: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    [
        Regex::new(&format!("^ *{JP} *")).unwrap(),
        Regex::new(&format!("(?i)^[ ,.;:()]*{EN}(?:[ ,.;:()]+|$)")).unwrap(),
        Regex::new(&format!(" *{JP} *$")).unwrap(),
        Regex::new(&format!("(?i)(?:^|[ ,.;:()]+)(?:{EN}|SE)[ ,.;:()]*$")).unwrap(),
    ]
});

fn clean(value: &str) -> String {
    let mut output = String::new();
    let mut whitespace = false;
    for c in value.nfkc() {
        if py_isspace(c) {
            if !whitespace {
                output.push(' ');
            }
            whitespace = true;
        } else {
            whitespace = false;
            output.push(c);
        }
    }
    output
        .trim_matches([' ', ',', '.', ';', ':', '・', '、', '。'])
        .to_owned()
}

pub fn normalize_applicant(value: &str) -> String {
    let original = clean(value);
    let mut current = original.clone();
    loop {
        let mut trimmed = std::borrow::Cow::Borrowed(current.as_str());
        for marker in LEGAL.iter() {
            if let Some(found) = marker.find(&trimmed) {
                let (start, end) = (found.start(), found.end());
                if start == 0 {
                    trimmed = match trimmed {
                        std::borrow::Cow::Borrowed(value) => {
                            std::borrow::Cow::Borrowed(&value[end..])
                        }
                        std::borrow::Cow::Owned(mut value) => {
                            value.drain(..end);
                            std::borrow::Cow::Owned(value)
                        }
                    };
                } else {
                    trimmed.to_mut().truncate(start);
                }
            }
        }
        let next = clean(&trimmed);
        if current == next {
            break;
        }
        current = next;
    }
    if current.is_empty() {
        original
    } else {
        current
    }
}
