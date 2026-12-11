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

static EXTENDED_LEGAL: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    let jp = r"(?:国立研究開発法人|国立大学法人|独立行政法人|学校法人|一般社団法人|公益社団法人|一般財団法人|公益財団法人)";
    let en = r"(?:PTE\.? *LTD\.?|PTY\.? *LTD\.?|SDN\.? *BHD\.?|SP\.? *Z *O\.? *O\.?|S\.? *A\.? *S\.?|S\.? *R\.? *L\.?|A/S|A\.? *G\.?|S\.? *A\.?|B\.? *V\.?|N\.? *V\.?|PLC|AB|OY|CO\.?)";
    [
        Regex::new(&format!("^ *{jp} *")).unwrap(),
        Regex::new(&format!("(?i)^[ ,.;:()]*{en}(?:[ ,.;:()]+|$)")).unwrap(),
        Regex::new(&format!(" *{jp} *$")).unwrap(),
        Regex::new(&format!("(?i)(?:^|[ ,.;:()]+){en}[ ,.;:()]*$")).unwrap(),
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

pub fn normalize_applicant(value: &str, extended: bool) -> String {
    let additional = if extended {
        EXTENDED_LEGAL.as_slice()
    } else {
        &[]
    };
    let original = clean(value);
    let mut current = original.clone();
    loop {
        let mut trimmed = std::borrow::Cow::Borrowed(current.as_str());
        for marker in additional.iter().chain(LEGAL.iter()) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_forms_and_token_boundaries() {
        for (input, expected) in [
            ("国立研究開発法人 産業技術総合研究所", "産業技術総合研究所"),
            ("国立大学法人東京大学", "東京大学"),
            ("Example Pte. Ltd.", "Example"),
            ("Example Pty. Ltd.", "Example"),
            ("Example Sdn. Bhd.", "Example"),
            ("Example Sp. z o.o.", "Example"),
            ("A.G. Example", "Example"),
            ("Example S.A.S.", "Example"),
            ("Example S.r.l.", "Example"),
            ("Example B.V.", "Example"),
            ("Example N.V.", "Example"),
            ("Example A/S", "Example"),
            ("Example Oy", "Example"),
            ("Example AB", "Example"),
            ("Example PLC", "Example"),
        ] {
            assert_eq!(normalize_applicant(input, true), expected);
        }
        for name in [
            "Cobalt",
            "Continental",
            "Cosmetics",
            "Incandescent",
            "AgriTech",
            "Abacus",
            "Oyama",
            "ABCD",
        ] {
            assert_eq!(normalize_applicant(name, true), name);
        }
        assert_eq!(normalize_applicant("Example AG", false), "Example AG");
    }
}
