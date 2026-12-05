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
// The address type is stored at the start of KLADR's house label for estates,
// buildings and stand-alone structures. Preserve it in the displayed address.
const REGISTRY_TYPES: &[(&str, &str, &str)] = &[
    ("домовладение", "двлд", "домовладение"),
    ("владение", "влд", "вл."),
    ("вл.", "влд", "вл."),
    ("здание", "зд", "зд."),
    ("сооружение", "соор", "соор."),
];
pub(crate) fn typed_prefix(text: &str) -> (&'static str, &str) {
    for &(full, short, _) in REGISTRY_TYPES {
        if let Some(tail) = text.strip_prefix(full).or_else(|| text.strip_prefix(short)) {
            return (short, tail.trim_start_matches('.').trim_start());
        }
    }
    ("", text)
}
pub fn display(key: &str) -> String {
    let (kind, key) = typed_prefix(key);
    let mut s = REGISTRY_TYPES
        .iter()
        .find(|(_, short, _)| *short == kind)
        .map_or_else(String::new, |(_, _, word)| format!("{word} "));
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

pub fn address_label(key: &str) -> String {
    let label = display(key);
    if typed_prefix(key).0.is_empty() {
        format!("дом {label}")
    } else {
        label
    }
}

fn canonical_letter(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'a' => 'а',
            'b' => 'в',
            'c' => 'с',
            'e' => 'е',
            'h' => 'н',
            'k' => 'к',
            'm' => 'м',
            'o' => 'о',
            'p' => 'р',
            't' => 'т',
            'x' => 'х',
            'y' => 'у',
            _ => c,
        })
        .collect()
}
// Keep every requested component distinct. A slash is not a corpus, and an
// omitted denominator may only match a house with the same numerator.
#[derive(Default, Debug)]
pub(crate) struct Parts {
    kind: &'static str,
    base: String,
    denominator: String,
    denominator_letter: String,
    letter: String,
    corpus: String,
    building: String,
    facility: String,
}

static COMPONENTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^([0-9]+|\*)(?:лит)?([а-яёa-z]*?|\*)(?:/([0-9]+|\*)(?:лит)?([а-яёa-z]*?|\*))?(?:к([0-9]+[а-яёa-z]?|\*))?(?:стр([0-9]+[а-яёa-z]?|\*))?(?:соор([0-9]+[а-яёa-z]?|\*))?$"
).unwrap()
});

impl Parts {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (kind, text) = typed_prefix(text);
        if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
            return Some(Self {
                kind,
                base: text.to_owned(),
                ..Self::default()
            });
        }
        let m = COMPONENTS.captures(text)?;
        let field = |i| m.get(i).map_or("", |v| v.as_str());
        Some(Self {
            kind,
            base: field(1).into(),
            denominator: field(3).into(),
            denominator_letter: canonical_letter(field(4)),
            letter: canonical_letter(field(2)),
            corpus: field(5).into(),
            building: field(6).into(),
            facility: field(7).into(),
        })
    }

    pub(crate) fn even_corpus(&self) -> Option<u32> {
        self.corpus
            .parse()
            .ok()
            .filter(|n: &u32| *n > 0 && n % 2 == 0)
    }

    pub(crate) fn base(&self) -> &str {
        &self.base
    }

    // 0 = full, 1 = a fractional address by its numerator,
    // 2 = the registry only has a more specific corpus/building.
    pub(crate) fn match_rank(&self, candidate: &Self, multiple: bool) -> Option<u8> {
        fn fits(want: &str, value: &str) -> bool {
            if want == "*" {
                !value.is_empty()
            } else {
                want == value
            }
        }
        let base_matches = if multiple {
            let divisor = self.base.parse::<u64>().ok()?;
            let number = candidate.base.parse::<u64>().ok()?;
            number > 0 && number.checked_rem(divisor) == Some(0)
        } else {
            fits(&self.base, &candidate.base)
        };
        if (!self.kind.is_empty() && self.kind != candidate.kind)
            || !base_matches
            || !fits(&self.letter, &candidate.letter)
        {
            return None;
        }
        let mut rank = 0;
        if self.denominator.is_empty() && !candidate.denominator.is_empty() {
            rank = 1;
        } else if !fits(&self.denominator, &candidate.denominator)
            || !fits(&self.denominator_letter, &candidate.denominator_letter)
        {
            return None;
        }
        for (want, actual) in [
            (&self.corpus, &candidate.corpus),
            (&self.building, &candidate.building),
            (&self.facility, &candidate.facility),
        ] {
            if want.is_empty() && !actual.is_empty() {
                if candidate.denominator.is_empty()
                    || !(self.denominator.is_empty() || self.denominator == "*")
                {
                    rank = 2;
                } else {
                    rank = rank.max(1);
                }
            } else if !fits(want, actual) {
                return None;
            }
        }
        Some(rank)
    }
}
