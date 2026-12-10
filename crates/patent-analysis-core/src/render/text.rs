use unicode_segmentation::UnicodeSegmentation;

const _: () = assert!(
    unicode_segmentation::UNICODE_VERSION.0 == 16
        && unicode_segmentation::UNICODE_VERSION.1 == 0
        && unicode_segmentation::UNICODE_VERSION.2 == 0
);

pub(super) fn safe(value: &str) -> bool {
    !value.chars().any(|character| {
        let code = u32::from(character);
        matches!(
            code,
            0..=0x1f | 0x7f..=0x9f | 0x61c | 0x200e..=0x200f | 0x202a..=0x202e
                | 0x2066..=0x2069 | 0xfdd0..=0xfdef
        ) || code & 0xffff >= 0xfffe
    })
}

pub(super) fn graphemes(value: &str) -> usize {
    value.graphemes(true).count()
}

pub(super) fn clusters(value: &str) -> Vec<&str> {
    value.graphemes(true).collect()
}
