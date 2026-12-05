use regex::{Captures, Regex};
use std::{borrow::Cow, sync::LazyLock};

// Keep compact database keys, but accept both abbreviated and written-out address parts.
static MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\s*(корпус|корп|строение|стр|сооружение|соор|литера|лит|к|с)\.?\s*([0-9а-яёa-z])",
    )
    .unwrap()
});
static PRINT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(соор|стр|лит|к)([0-9а-яёa-z])").unwrap());
static SLASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*/\s*").unwrap());
pub fn database_labels(raw: &str) -> Cow<'_, str> {
    if raw
        .bytes()
        .all(|c| c.is_ascii_digit() || matches!(c, b',' | b';' | b'/' | b'-'))
    {
        return Cow::Borrowed(raw);
    }
    if !(raw.contains([' ', '.'])
        || raw.contains("корп")
        || raw.contains("строение")
        || raw.contains("сооружение")
        || raw.contains("литера")
        || raw
            .split('с')
            .skip(1)
            .any(|s| s.as_bytes().first().is_some_and(u8::is_ascii_digit)))
    {
        return Cow::Borrowed(raw);
    }
    let s = MARKER.replace_all(raw, |c: &Captures| {
        let key = match &c[1] {
            "корпус" | "корп" | "к" => "к",
            "строение" | "стр" | "с" => "стр",
            "сооружение" | "соор" => "соор",
            _ => "лит",
        };
        format!("{key}{}", &c[2])
    });
    let text = SLASH.replace_all(&s, "/").into_owned();
    Cow::Owned(text)
}
pub fn display(key: &str) -> String {
    let mut s = String::new();
    let mut pos = 0;
    for c in PRINT.captures_iter(key) {
        let hit = c.get(0).unwrap();
        s.push_str(&key[pos..hit.start()].to_uppercase());
        s.push_str(match &c[1] {
            "к" => " корп. ",
            "стр" => " стр. ",
            "соор" => " соор. ",
            _ => " лит. ",
        });
        s.push_str(&c[2].to_uppercase());
        pos = hit.end();
    }
    s.push_str(&key[pos..].to_uppercase());
    s
}
