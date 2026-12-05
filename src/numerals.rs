// Street names keep their official spelling for display. Only the puzzle's
// letter sequence uses the spoken form of each number.
use regex::{Captures, Regex};
use std::sync::LazyLock;

static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)([0-9]+)(?:[-‑–](ого|его|ому|ему|ыми|ими|ой|ый|ий|ая|яя|ое|ее|ые|ие|ых|их|ым|им|го|му|ом|ем|й|я|е|ю|х|м)\b)?"
).unwrap()
});
const ONES: [&str; 20] = [
    "ноль",
    "один",
    "два",
    "три",
    "четыре",
    "пять",
    "шесть",
    "семь",
    "восемь",
    "девять",
    "десять",
    "одиннадцать",
    "двенадцать",
    "тринадцать",
    "четырнадцать",
    "пятнадцать",
    "шестнадцать",
    "семнадцать",
    "восемнадцать",
    "девятнадцать",
];
const TENS: [&str; 10] = [
    "",
    "",
    "двадцать",
    "тридцать",
    "сорок",
    "пятьдесят",
    "шестьдесят",
    "семьдесят",
    "восемьдесят",
    "девяносто",
];
const HUNDREDS: [&str; 10] = [
    "",
    "сто",
    "двести",
    "триста",
    "четыреста",
    "пятьсот",
    "шестьсот",
    "семьсот",
    "восемьсот",
    "девятьсот",
];
const ORD: [&str; 20] = [
    "нулевой",
    "первый",
    "второй",
    "третий",
    "четвёртый",
    "пятый",
    "шестой",
    "седьмой",
    "восьмой",
    "девятый",
    "десятый",
    "одиннадцатый",
    "двенадцатый",
    "тринадцатый",
    "четырнадцатый",
    "пятнадцатый",
    "шестнадцатый",
    "семнадцатый",
    "восемнадцатый",
    "девятнадцатый",
];
const ORD_TENS: [&str; 10] = [
    "",
    "",
    "двадцатый",
    "тридцатый",
    "сороковой",
    "пятидесятый",
    "шестидесятый",
    "семидесятый",
    "восьмидесятый",
    "девяностый",
];
const ORD_HUNDREDS: [&str; 10] = [
    "",
    "сотый",
    "двухсотый",
    "трёхсотый",
    "четырёхсотый",
    "пятисотый",
    "шестисотый",
    "семисотый",
    "восьмисотый",
    "девятисотый",
];

fn under_thousand(n: usize, feminine: bool, ordinal: bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    if n >= 100 {
        out.push(if ordinal && n % 100 == 0 {
            ORD_HUNDREDS[n / 100]
        } else {
            HUNDREDS[n / 100]
        });
    }
    let rest = n % 100;
    if rest >= 20 {
        out.push(if ordinal && rest % 10 == 0 {
            ORD_TENS[rest / 10]
        } else {
            TENS[rest / 10]
        });
    }
    let unit = if rest < 20 { rest } else { rest % 10 };
    if unit != 0 || n == 0 {
        out.push(if ordinal {
            ORD[unit]
        } else if feminine && unit == 1 {
            "одна"
        } else if feminine && unit == 2 {
            "две"
        } else {
            ONES[unit]
        });
    }
    out
}
fn number(n: usize, ordinal: bool) -> String {
    let thousands = n / 1000;
    let rem = n % 1000;
    let mut out = Vec::new();
    if thousands > 0 {
        if ordinal && rem == 0 && thousands <= 9 {
            return [
                "",
                "тысячный",
                "двухтысячный",
                "трёхтысячный",
                "четырёхтысячный",
                "пятитысячный",
                "шеститысячный",
                "семитысячный",
                "восьмитысячный",
                "девятитысячный",
            ][thousands]
                .into();
        }
        // In Russian years "1905" starts with "тысяча", without "одна".
        if thousands != 1 {
            out.extend(under_thousand(thousands, true, false));
        }
        out.push(if ordinal && rem == 0 {
            "тысячный"
        } else if (11..=14).contains(&(thousands % 100)) {
            "тысяч"
        } else {
            match thousands % 10 {
                1 => "тысяча",
                2..=4 => "тысячи",
                _ => "тысяч",
            }
        });
    }
    if rem != 0 || n == 0 {
        out.extend(under_thousand(rem, false, ordinal));
    }
    out.join(" ")
}
fn inflect(masc: &str, ending: &str) -> String {
    let (begin, last) = masc.rsplit_once(' ').unwrap_or(("", masc));
    let soft = last == "третий";
    let stem = if soft {
        "треть"
    } else {
        last.strip_suffix("ый")
            .or_else(|| last.strip_suffix("ой"))
            .or_else(|| last.strip_suffix("ий"))
            .unwrap_or(last)
    };
    let ending = match ending {
        "я" | "ая" | "яя" => {
            if soft {
                "я"
            } else {
                "ая"
            }
        }
        "е" | "ое" | "ее" => {
            if soft {
                "е"
            } else {
                "ое"
            }
        }
        "го" | "ого" | "его" => {
            if soft {
                "его"
            } else {
                "ого"
            }
        }
        "му" | "ому" | "ему" => {
            if soft {
                "ему"
            } else {
                "ому"
            }
        }
        "ю" => {
            if soft {
                "ю"
            } else {
                "ую"
            }
        }
        "ых" | "их" | "х" => {
            if soft {
                "их"
            } else {
                "ых"
            }
        }
        "ые" | "ие" => {
            if soft {
                "и"
            } else {
                "ые"
            }
        }
        "ой" => {
            if soft {
                "ей"
            } else {
                "ой"
            }
        }
        "ым" | "им" => {
            if soft {
                "им"
            } else {
                "ым"
            }
        }
        "м" | "ом" | "ем" => {
            if soft {
                "ем"
            } else {
                "ом"
            }
        }
        "ыми" | "ими" => {
            if soft {
                "ими"
            } else {
                "ыми"
            }
        }
        _ => return masc.into(),
    };
    format!(
        "{}{}{}{}",
        begin,
        if begin.is_empty() { "" } else { " " },
        stem,
        ending
    )
}
fn anniversary(n: usize) -> String {
    // Use the spoken convention supplied for "850-летия": восемьсот пятидесятилетия.
    let card = number(n, false);
    let (prefix, last) = card.rsplit_once(' ').unwrap_or(("", &card));
    let joining = match last {
        "один" => "одно",
        "два" => "двух",
        "три" => "трёх",
        "четыре" => "четырёх",
        "сорок" => "сорока",
        "девяносто" => "девяносто",
        "сто" => "сто",
        "двести" => "двухсот",
        "триста" => "трёхсот",
        "четыреста" => "четырёхсот",
        "пятьсот" => "пятисот",
        "шестьсот" => "шестисот",
        "семьсот" => "семисот",
        "восемьсот" => "восьмисот",
        "девятьсот" => "девятисот",
        "пятьдесят" => "пятидесяти",
        "шестьдесят" => "шестидесяти",
        "семьдесят" => "семидесяти",
        "восемьдесят" => "восьмидесяти",
        _ => {
            return format!(
                "{}{}{}и",
                prefix,
                if prefix.is_empty() { "" } else { " " },
                last.trim_end_matches('ь')
            );
        }
    };
    format!(
        "{}{}{}",
        prefix,
        if prefix.is_empty() { "" } else { " " },
        joining
    )
}
pub fn spoken(name: &str, kind: &str) -> String {
    if !name.bytes().any(|b| b.is_ascii_digit()) {
        return name.into();
    }
    NUMBER
        .replace_all(name, |m: &Captures| {
            let digits = &m[1];
            let Ok(n) = digits.parse::<usize>() else {
                return digits
                    .chars()
                    .map(|c| ONES[c.to_digit(10).unwrap() as usize])
                    .collect::<Vec<_>>()
                    .join(" ");
            };
            if n > 999999 {
                return digits
                    .chars()
                    .map(|c| ONES[c.to_digit(10).unwrap() as usize])
                    .collect::<Vec<_>>()
                    .join(" ");
            }
            if let Some(e) = m.get(2) {
                return inflect(&number(n, true), &e.as_str().to_lowercase());
            }
            let tail = name[m.get(0).unwrap().end()..]
                .trim_start_matches([' ', '-', '‑', '–'])
                .split(|c: char| !c.is_alphabetic())
                .next()
                .unwrap_or("")
                .to_lowercase();
            if matches!(
                tail.as_str(),
                "января"
                    | "февраля"
                    | "марта"
                    | "апреля"
                    | "мая"
                    | "июня"
                    | "июля"
                    | "августа"
                    | "сентября"
                    | "октября"
                    | "ноября"
                    | "декабря"
                    | "года"
            ) {
                return inflect(&number(n, true), "го");
            }
            if tail.starts_with("лети") {
                return anniversary(n);
            }
            if !tail.is_empty()
                && !matches!(
                    tail.as_str(),
                    "лет" | "годы" | "годов" | "км" | "километров"
                )
            {
                let ending = match kind.trim_end_matches('.') {
                    "ул"
                    | "улица"
                    | "линия"
                    | "лн"
                    | "пл"
                    | "площадь"
                    | "наб"
                    | "набережная"
                    | "дор"
                    | "дорога"
                    | "аллея" => "я",
                    "ш" | "шоссе" | "кольцо" => "е",
                    _ => "й",
                };
                return inflect(&number(n, true), ending);
            }
            number(n, false)
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn competition_readings() {
        for (src, want) in [
            ("9 Мая", "девятого Мая"),
            ("5-й Донской", "пятый Донской"),
            ("1-я Тверская", "первая Тверская"),
            ("3-я улица", "третья улица"),
            ("850-летия Москвы", "восемьсот пятидесяти-летия Москвы"),
            ("1905 года", "тысяча девятьсот пятого года"),
            ("50 лет Октября", "пятьдесят лет Октября"),
            ("23-го Августа", "двадцать третьего Августа"),
        ] {
            assert_eq!(
                spoken(src, "ул").replace('-', "").to_lowercase(),
                want.replace('-', "").to_lowercase(),
                "{src}"
            );
        }
    }
}
