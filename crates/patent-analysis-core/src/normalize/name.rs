use unicode_normalization::UnicodeNormalization;

fn cjk(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{2fdf}' | '\u{3005}' | '\u{3007}'
        | '\u{3040}'..='\u{30ff}' | '\u{3100}'..='\u{312f}' | '\u{3130}'..='\u{318f}'
        | '\u{31a0}'..='\u{31bf}' | '\u{31f0}'..='\u{31ff}' | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}' | '\u{a960}'..='\u{a97f}' | '\u{ac00}'..='\u{d7ff}'
        | '\u{f900}'..='\u{faff}' | '\u{16fe0}'..='\u{16fff}'
        | '\u{1aff0}'..='\u{1b16f}' | '\u{20000}'..='\u{2fa1f}' | '\u{30000}'..='\u{323af}')
}

pub fn compact(value: &str) -> String {
    let mut output = String::new();
    let mut previous = None;
    let mut space = false;
    for current in value.nfkc() {
        if crate::unicode16::py_isspace(current) {
            space = true;
            continue;
        }
        if space && previous.is_some_and(|left| !(cjk(left) && cjk(current))) {
            output.push(' ');
        }
        output.push(current);
        previous = Some(current);
        space = false;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_are_removed_only_between_cjk_characters() {
        assert_eq!(compact("山 田 太 郎"), "山田太郎");
        assert_eq!(compact("山田　太郎"), "山田太郎");
        assert_eq!(compact("  Ｊａｎｅ　Ｄｏｅ "), "Jane Doe");
        assert_eq!(compact("김 민수 田 中"), "김민수田中");
        assert_eq!(compact("田中 Jane"), "田中 Jane");
        assert_eq!(compact("𠮷 田"), "𠮷田");
    }
}
