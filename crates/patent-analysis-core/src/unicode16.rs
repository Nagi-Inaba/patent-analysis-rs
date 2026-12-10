mod tables {
    include!("unicode16_tables.rs");
}

fn in_ranges(character: char, ranges: &[(u32, u32)]) -> bool {
    let code = character as u32;
    let index = ranges.partition_point(|&(_, end)| end < code);
    ranges.get(index).is_some_and(|&(start, _)| start <= code)
}

pub fn lowercase(value: &str) -> String {
    if value.is_ascii() {
        return value.to_ascii_lowercase();
    }
    let mut output = String::with_capacity(value.len());
    let mut follows_cased = false;
    for (offset, character) in value.char_indices() {
        if character == 'Σ'
            && follows_cased
            && !value[offset + character.len_utf8()..]
                .chars()
                .find(|&next| !in_ranges(next, tables::IGNORABLE))
                .is_some_and(|next| in_ranges(next, tables::CASED))
        {
            output.push('ς');
        } else if let Ok(index) =
            tables::LOWER.binary_search_by_key(&(character as u32), |&(code, _)| code)
        {
            output.push_str(tables::LOWER[index].1);
        } else {
            output.push(character);
        }
        if !in_ranges(character, tables::IGNORABLE) {
            follows_cased = in_ranges(character, tables::CASED);
        }
    }
    output
}

pub fn control_or_format(character: char) -> bool {
    in_ranges(character, tables::CONTROL_OR_FORMAT)
}

pub fn py_isspace(character: char) -> bool {
    in_ranges(character, tables::PY_WHITESPACE)
}

pub fn trim(value: &str) -> &str {
    value.trim_matches(py_isspace)
}

pub fn decimal_digit(character: char) -> Option<u8> {
    if character.is_ascii() {
        return character.is_ascii_digit().then(|| character as u8 - b'0');
    }
    tables::PY_DECIMAL
        .binary_search_by_key(&(character as u32), |&(code, _)| code)
        .ok()
        .map(|index| tables::PY_DECIMAL[index].1)
}

pub fn decimal_pattern() -> String {
    let mut pattern = String::from("[");
    for &(code, digit) in tables::PY_DECIMAL {
        if digit == 0 {
            pattern.push_str(&format!("\\x{{{code:x}}}-\\x{{{:x}}}", code + 9));
        }
    }
    pattern.push(']');
    pattern
}

fn transform(value: &str, mappings: &[(u32, &str)]) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        if let Ok(index) = mappings.binary_search_by_key(&(character as u32), |&(code, _)| code) {
            output.push_str(mappings[index].1);
        } else {
            output.push(character);
        }
    }
    output
}

pub fn uppercase(value: &str) -> String {
    if value.is_ascii() {
        value.to_ascii_uppercase()
    } else {
        transform(value, tables::UPPER)
    }
}

pub fn casefold(value: &str) -> String {
    if value.is_ascii() {
        value.to_ascii_lowercase()
    } else {
        transform(value, tables::CASEFOLD)
    }
}
