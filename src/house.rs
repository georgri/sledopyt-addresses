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
// A house label references a small shared vocabulary (e.g. "1", "а", "стр").
// Empty and wildcard are distinct from a query component absent from the registry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Component(u32);
impl Component {
    const EMPTY: Self = Self(0);
    const ANY: Self = Self(1);
    const UNKNOWN: Self = Self(u32::MAX);

    fn matches(self, actual: Self) -> bool {
        if self == Self::ANY {
            actual != Self::EMPTY
        } else {
            self == actual
        }
    }
}

#[derive(Default)]
pub(crate) struct Components(std::collections::HashMap<Box<str>, Component>);
impl Components {
    fn lookup(&self, text: &str) -> Component {
        match text {
            "" => Component::EMPTY,
            "*" => Component::ANY,
            _ => self.0.get(text).copied().unwrap_or(Component::UNKNOWN),
        }
    }

    pub(crate) fn parse_label(&mut self, text: &str) -> Option<Parts> {
        Parts::parse(text, |s| {
            let known = self.lookup(s);
            if known != Component::UNKNOWN {
                return known;
            }
            let next = u32::try_from(self.0.len() + 2).expect("too many house components");
            assert_ne!(next, Component::UNKNOWN.0);
            let id = Component(next);
            self.0.insert(s.into(), id);
            id
        })
    }

    pub(crate) fn parse_query(&self, text: &str) -> Option<Parts> {
        Parts::parse(text, |s| self.lookup(s))
    }
}

#[derive(Default, Debug)]
pub(crate) struct Parts {
    kind: Component,
    pub(crate) base: Component,
    denominator: Component,
    denominator_letter: Component,
    letter: Component,
    corpus: Component,
    building: Component,
    facility: Component,
    // Preserve textual equality ("01" vs "1") as well as numeric operations.
    number: Option<std::num::NonZeroU64>,
    even_corpus: Option<std::num::NonZeroU32>,
}

static COMPONENTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^([0-9]+|\*)(?:лит)?([а-яёa-z]*?|\*)(?:/([0-9]+|\*)(?:лит)?([а-яёa-z]*?|\*))?(?:к([0-9]+[а-яёa-z]?|\*))?(?:стр([0-9]+[а-яёa-z]?|\*))?(?:соор([0-9]+[а-яёa-z]?|\*))?$"
).unwrap()
});

impl Parts {
    fn parse(text: &str, mut component: impl FnMut(&str) -> Component) -> Option<Self> {
        let (kind, text) = typed_prefix(text);
        if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
            return Some(Self {
                kind: component(kind),
                base: component(text),
                number: text.parse().ok(),
                ..Self::default()
            });
        }
        let m = COMPONENTS.captures(text)?;
        let field = |i| m.get(i).map_or("", |v| v.as_str());
        Some(Self {
            kind: component(kind),
            base: component(field(1)),
            denominator: component(field(3)),
            denominator_letter: component(&canonical_letter(field(4))),
            letter: component(&canonical_letter(field(2))),
            corpus: component(field(5)),
            building: component(field(6)),
            facility: component(field(7)),
            number: field(1).parse().ok(),
            even_corpus: field(5)
                .parse::<std::num::NonZeroU32>()
                .ok()
                .filter(|n| n.get() % 2 == 0),
        })
    }

    pub(crate) fn even_corpus(&self) -> Option<u32> {
        self.even_corpus.map(|n| n.get())
    }

    // 0 = full, 1 = a fractional address by its numerator,
    // 2 = the registry only has a more specific corpus/building.
    pub(crate) fn match_rank(&self, candidate: &Self, multiple: bool) -> Option<u8> {
        let base_matches = if multiple {
            candidate.number?.get() % self.number?.get() == 0
        } else {
            self.base.matches(candidate.base)
        };
        if (self.kind != Component::EMPTY && self.kind != candidate.kind)
            || !base_matches
            || !self.letter.matches(candidate.letter)
        {
            return None;
        }
        let mut rank = 0;
        if (self.denominator == Component::EMPTY) && candidate.denominator != Component::EMPTY {
            rank = 1;
        } else if !self.denominator.matches(candidate.denominator)
            || !self
                .denominator_letter
                .matches(candidate.denominator_letter)
        {
            return None;
        }
        for (want, actual) in [
            (self.corpus, candidate.corpus),
            (self.building, candidate.building),
            (self.facility, candidate.facility),
        ] {
            if want == Component::EMPTY && actual != Component::EMPTY {
                if candidate.denominator == Component::EMPTY
                    || !((self.denominator == Component::EMPTY)
                        || self.denominator == Component::ANY)
                {
                    rank = 2;
                } else {
                    rank = rank.max(1);
                }
            } else if !want.matches(actual) {
                return None;
            }
        }
        Some(rank)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_components_preserve_text_and_numeric_matching() {
        let mut components = Components::default();
        let actual = components.parse_label("014/2bк04").unwrap();
        let rank = |q, multiple| {
            components
                .parse_query(q)
                .unwrap()
                .match_rank(&actual, multiple)
        };
        assert_eq!(rank("014/2вк04", false), Some(0));
        assert_eq!(rank("14/2вк04", false), None);
        assert_eq!(rank("014/2вк4", false), None);
        assert_eq!(rank("014/2*к*", false), Some(0));
        assert_eq!(rank("014/2як04", false), None);
        assert_eq!(rank("7/2вк04", true), Some(0));
        assert_eq!(rank("0/2вк04", true), None);
        assert_eq!(actual.even_corpus(), Some(4));
    }
}
