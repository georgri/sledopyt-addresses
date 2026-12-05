use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};

static TERM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([+-]?[0-9]+)(?:\*x([0-9]+))?$").unwrap());
static SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)["“”']([а-яёa-z])["“”']$"#).unwrap());

struct NumberExpr {
    expression: Option<crate::arithmetic::Expr>,
    constant: i64,
    coefficients: BTreeMap<usize, i64>,
    suffix: String,
    pub normalized: String,
}

impl NumberExpr {
    pub fn parse(raw: &str) -> Result<Self> {
        ensure!(!raw.trim().is_empty(), "formula is empty");
        let text: String = raw
            .trim()
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| match c {
                '−' | '—' | '–' => '-',
                'х' | 'Х' | 'X' => 'x',
                '·' | '∙' | '•' | '×' | '⋅' => '*',
                '÷' => ':',
                '₀'..='₉' => char::from(b'0' + (c as u32 - '₀' as u32) as u8),
                '«' | '»' | '“' | '”' => '"',
                other => other,
            })
            .collect();
        let (expr, suffix) = if let Some(cap) = SUFFIX.captures(&text) {
            let prefix = &text[..cap.get(0).unwrap().start()];
            (
                prefix.strip_suffix('+').unwrap_or(prefix),
                cap[1].to_lowercase(),
            )
        } else if let Some((at, suffix)) = text.char_indices().last().filter(|(at, c)| {
            c.is_alphabetic()
                && !matches!(c, 'x' | 'n')
                && text[..*at].ends_with(|p: char| p.is_ascii_digit() || matches!(p, ')' | 'n'))
        }) {
            (&text[..at], suffix.to_lowercase().collect())
        } else {
            (text.as_str(), String::new())
        };
        ensure!(!expr.is_empty(), "formula has no numeric part");
        ensure!(expr.len() <= 256, "expression is too long");
        static IMPLICIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([0-9])([xn])").unwrap());
        let expanded = IMPLICIT.replace_all(expr, "${1}*${2}");
        let expr = expanded.as_ref();
        let linear = (|| -> Result<_> {
            let mut constant = 0i64;
            let mut coefficients = BTreeMap::<usize, i64>::new();
            let mut begin = 0;
            for end in expr
                .char_indices()
                .skip(1)
                .filter(|(_, c)| matches!(c, '+' | '-'))
                .map(|(i, _)| i)
                .chain(std::iter::once(expr.len()))
            {
                let piece = &expr[begin..end];
                let implicit;
                let (sign, body) = if let Some(t) = piece.strip_prefix('-') {
                    ("-", t)
                } else {
                    ("", piece.trim_start_matches('+'))
                };
                let piece = if body.starts_with('x') {
                    implicit = format!("{sign}1*{body}");
                    &implicit
                } else {
                    piece
                };
                let Some(cap) = TERM.captures(piece) else {
                    bail!("unsupported term: {piece}")
                };
                let n = cap[1].parse::<i64>().context("invalid number")?;
                if let Some(index) = cap.get(2) {
                    let idx = index
                        .as_str()
                        .parse::<usize>()
                        .ok()
                        .filter(|x| *x > 0)
                        .with_context(|| format!("invalid xi index in term: {piece}"))?;
                    let term = coefficients.entry(idx).or_default();
                    *term = term.checked_add(n).context("coefficient overflow")?;
                } else {
                    constant = constant.checked_add(n).context("constant overflow")?;
                }
                begin = end;
            }
            Ok((constant, coefficients))
        })();
        let (constant, coefficients) = match linear {
            Ok(values) => values,
            Err(_) => {
                let expression = crate::arithmetic::Expr::parse(expr)?;
                let normalized = if suffix.is_empty() {
                    expr.to_owned()
                } else {
                    format!("{expr} + \"{suffix}\"")
                };
                return Ok(Self {
                    expression: Some(expression),
                    constant: 0,
                    coefficients: BTreeMap::new(),
                    suffix,
                    normalized,
                });
            }
        };
        let mut terms = Vec::new();
        if constant != 0 {
            terms.push(constant.to_string());
        }
        for (&idx, &n) in &coefficients {
            if n != 0 {
                terms.push(format!("{n}*x{idx}"));
            }
        }
        if terms.is_empty() {
            terms.push("0".into());
        }
        let mut normalized = terms.join(" + ").replace("+ -", "- ");
        if !suffix.is_empty() {
            normalized.push_str(&format!(" + \"{suffix}\""));
        }
        Ok(Self {
            expression: None,
            constant,
            coefficients,
            suffix,
            normalized,
        })
    }

    fn house(&self, letters: &[u8], count: usize) -> Option<String> {
        if let Some(expr) = &self.expression {
            return Some(format!("{}{}", expr.positive(letters, count)?, self.suffix));
        }
        let mut n = self.constant;
        for (&index, &coefficient) in &self.coefficients {
            n = n.checked_add(coefficient.checked_mul(i64::from(*letters.get(index - 1)?))?)?;
        }
        (n > 0).then(|| format!("{n}{}", self.suffix))
    }
}

pub struct StreetName {
    positions: Box<[u8]>,
    count: usize,
}

pub fn letters(name: &str, kind: &str) -> Box<[u8]> {
    street_name(name, kind).positions
}

pub fn street_name(name: &str, kind: &str) -> StreetName {
    // KLADR omits the dots in some street names. These word forms have an
    // attested reading; replacing every е would change other names.
    let spoken = crate::numerals::spoken(name, kind).to_lowercase();
    static UNDOTTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:зеленая|зеленый|зеленое|черноозерский|барашевский)\b").unwrap()
    });
    let spoken = UNDOTTED.replace_all(&spoken, |m: &regex::Captures| match &m[0] {
        "зеленая" => "зелёная",
        "зеленый" => "зелёный",
        "зеленое" => "зелёное",
        "черноозерский" => "чёрноозёрский",
        _ => "барашёвский",
    });
    let positions = spoken
        .chars()
        .filter_map(|c| match c {
            'а'..='е' => Some((c as u32 - 'а' as u32 + 1) as u8),
            'ё' => Some(7),
            'ж'..='я' => Some((c as u32 - 'а' as u32 + 2) as u8),
            _ => None,
        })
        .collect();
    StreetName {
        positions,
        count: spoken.chars().filter(|c| c.is_alphabetic()).count(),
    }
}

static PART: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)/|корпус|корп\.?|к\.?|строение|стр\.?|сооружение|соор\.?|литера|лит\.?|с\.?")
        .unwrap()
});
static LITERAL_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^([0-9]+)([а-яёa-z])$").unwrap());

pub struct Formula {
    base: Option<NumberExpr>,
    pub(crate) largest_even_corpus: bool,
    pub(crate) multiple: bool,
    source_letters: Option<StreetName>,
    registry_kind: &'static str,
    parts: Vec<(&'static str, Operand)>,
    pub normalized: String,
}
enum Operand {
    Expr(NumberExpr),
    Letter(String),
    AlphabetLetter(NumberExpr),
}

fn operand(s: &str, marker: &str) -> Result<Operand> {
    let s = s.trim().trim_end_matches(',').trim();
    if s == "*" {
        return Ok(Operand::Letter("*".into()));
    }
    if marker == "лит" {
        let v = s.trim_matches(['"', '“', '”', '\'']).to_lowercase();
        if v == "*"
            || (v.chars().count() == 1
                && v.chars().all(char::is_alphabetic)
                && (v != "n" || s != "n"))
        {
            return Ok(Operand::Letter(v));
        }
        let letter = NumberExpr::parse(s)?;
        ensure!(
            letter.suffix.is_empty(),
            "expected an alphabet position for the letter"
        );
        return Ok(Operand::AlphabetLetter(letter));
    }
    let expanded;
    let s = if let Some(c) = LITERAL_SUFFIX.captures(s).filter(|c| &c[2] != "n") {
        expanded = format!("{} + \"{}\"", &c[1], &c[2]);
        &expanded
    } else {
        s
    };
    Ok(Operand::Expr(NumberExpr::parse(s)?))
}
impl Formula {
    pub fn parse(raw: &str) -> Result<Self> {
        ensure!(raw.len() <= 2048, "query is too long");
        let (source, raw) = raw
            .split_once('→')
            .or_else(|| raw.split_once("->"))
            .map_or((None, raw), |(name, expr)| (Some(name.trim()), expr));
        let source_letters = source.map(|name| street_name(name, ""));
        ensure!(
            source_letters.as_ref().is_none_or(|v| v.count > 0),
            "empty source name"
        );
        let lower = raw.trim().trim_end_matches(['.', ';']).to_lowercase();
        // A written «дробь» marks the address separator. Other slashes in
        // the same expression denote arithmetic division.
        static WRITTEN_SLASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bдробь\b").unwrap());
        let lower = if WRITTEN_SLASH.is_match(&lower) {
            WRITTEN_SLASH
                .replace_all(&lower.replace('/', ":"), "/")
                .into_owned()
        } else {
            lower
        };
        let even_suffix = "с наибольшим четным корпусом";
        let largest_even_corpus = lower.replace('ё', "е").ends_with(even_suffix);
        let lower = if largest_even_corpus {
            let at = lower
                .char_indices()
                .rev()
                .nth(even_suffix.chars().count() - 1)
                .unwrap()
                .0;
            format!("{}, корп. *", lower[..at].trim_end())
        } else {
            lower
        };
        static FRACTION: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\(\s*с\s+дробью\s*\)|с\s+дробью\b|с\s+дробным\s+номером\b").unwrap()
        });
        static ANY_CORPUS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"с\s+номером\s+корпуса\s*(,|$)").unwrap());
        let lower = FRACTION.replace_all(&lower, "/*");
        let lower = ANY_CORPUS.replace_all(&lower, "корпус *$1");
        let lower = lower
            .replace("с номером корпуса", "корпус")
            .replace("с литерой", "литера")
            .replace("с литерою", "литера");
        static ANY_LETTER: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)(?:литера|лит\.?)\s*(,|$)").unwrap());
        let lower = ANY_LETTER.replace_all(&lower, "литера *$1");
        let (registry_kind, body) = crate::house::typed_prefix(lower.as_ref());
        let text = body
            .strip_prefix("дом")
            .or_else(|| body.strip_prefix("д."))
            .unwrap_or(body)
            .trim();
        let multiple = text.starts_with("кратно ");
        let text = text.strip_prefix("кратно ").unwrap_or(text).trim_start();
        let mut segments = Vec::new();
        let mut start = 0;
        let mut marker = "";
        let mut depth = 0i32;
        let mut scan = 0;
        for mat in PART.find_iter(text) {
            for c in text[scan..mat.start()].chars() {
                if c == '(' {
                    depth += 1
                } else if c == ')' {
                    depth -= 1
                }
            }
            scan = mat.end();
            if (depth > 0 || !matches!(marker, "" | "/")) && mat.as_str() == "/" {
                continue;
            }
            // A quoted suffix, or a terminal letter in a literal such as 21К, is part of the number.
            let before = &text[..mat.start()];
            let after = &text[mat.end()..];
            if before.ends_with(['"', '“', '”', '\''])
                || (matches!(mat.as_str(), "к" | "с")
                    && after.trim().chars().next().is_none_or(|c| {
                        !c.is_ascii_digit() && !matches!(c, 'n' | 'x' | 'х' | '+' | '-' | '(' | '*')
                    }))
            {
                continue;
            }
            segments.push((marker, &text[start..mat.start()]));
            marker = match mat.as_str().trim_end_matches('.') {
                "/" => "/",
                "к" | "корп" | "корпус" => "к",
                "с" | "стр" | "строение" => "стр",
                "сооружение" | "соор" => "соор",
                _ => "лит",
            };
            start = mat.end();
        }
        segments.push((marker, &text[start..]));
        let main = segments[0].1.trim().trim_end_matches(',').trim();
        let base = if (main == "*" || main.is_empty()) && segments.len() > 1 {
            None
        } else {
            let Operand::Expr(expr) = operand(main, "")? else {
                bail!("missing house expression")
            };
            Some(expr)
        };
        ensure!(
            !multiple || base.as_ref().is_some_and(|e| e.suffix.is_empty()),
            "expected a numeric divisor after кратно"
        );
        let mut normalized = base
            .as_ref()
            .map_or_else(|| "*".to_string(), |e| e.normalized.clone());
        let mut parts = Vec::new();
        for &(marker, s) in &segments[1..] {
            let value = operand(s, marker)?;
            let n = match &value {
                Operand::Expr(e) | Operand::AlphabetLetter(e) => &e.normalized,
                Operand::Letter(l) => l,
            };
            let label = match marker {
                "/" => " / ",
                "к" => ", корп. ",
                "стр" => ", стр. ",
                "соор" => ", соор. ",
                _ => ", лит. ",
            };
            normalized.push_str(label);
            normalized.push_str(n);
            parts.push((marker, value));
        }
        ensure!(
            base.is_some()
                || parts
                    .iter()
                    .any(|(_, v)| !matches!(v, Operand::Letter(l) if l=="*")),
            "at least one component must be specified"
        );
        if multiple {
            normalized = format!("кратно {normalized}");
        }
        if !registry_kind.is_empty() {
            normalized = format!("{registry_kind} {normalized}");
        }
        if largest_even_corpus {
            normalized.push_str(" (наибольший чётный)");
        }
        if let Some(name) = source {
            normalized = format!("{name} → {normalized}");
        }
        Ok(Self {
            multiple,
            largest_even_corpus,
            registry_kind,
            source_letters,
            base,
            parts,
            normalized,
        })
    }
    pub fn house(&self, letters: &[u8]) -> Option<String> {
        self.evaluate(letters, letters.len())
    }
    pub fn house_for(&self, name: &StreetName) -> Option<String> {
        self.evaluate(&name.positions, name.count)
    }
    fn evaluate(&self, letters: &[u8], count: usize) -> Option<String> {
        let (letters, count) = self
            .source_letters
            .as_ref()
            .map_or((letters, count), |n| (n.positions.as_ref(), n.count));
        let mut addr = if let Some(b) = &self.base {
            b.house(letters, count)?
        } else {
            "*".to_owned()
        };
        addr.insert_str(0, self.registry_kind);
        for (marker, v) in &self.parts {
            addr.push_str(marker);
            match v {
                Operand::Expr(e) => addr.push_str(&e.house(letters, count)?),
                Operand::Letter(l) => addr.push_str(l),
                Operand::AlphabetLetter(expr) => {
                    let position = expr.house(letters, count)?.parse::<usize>().ok()?;
                    addr.push(
                        "абвгдеёжзийклмнопрстуфхцчшщъыьэюя"
                            .chars()
                            .nth(position.checked_sub(1)?)?,
                    );
                }
            }
        }
        Some(addr)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn length_uses_the_spoken_name() {
        for (name, kind, query, expected) in [
            ("Донская", "ул", "N", "7"),
            ("Донская", "ул", "n − 1", "6"),
            ("9 Мая", "ул", "N", "11"),
            ("5-й Донской", "проезд", "2N", "24"),
            ("Сине-Жёлтая", "ул", "(N + X1+1):2, корп. N-9", "15к1"),
            ("АБ-III", "ул", "N, стр. N-3", "5стр2"),
            ("АБ", "ул", "Чкалов → X1+N", "31"),
            ("АБ", "ул", "12/N", "12/2"),
            ("АБ", "ул", "12кN", "12к2"),
        ] {
            assert_eq!(
                Formula::parse(query)
                    .unwrap()
                    .house_for(&street_name(name, kind))
                    .as_deref(),
                Some(expected),
                "{name} {query}"
            );
        }
        assert!(Formula::parse("NN").is_err());
    }
    #[test]
    fn arithmetic_and_address_division() {
        let v = [17, 18, 12, 4, 15, 3];
        for (text, want) in [
            ("(x3-x4)*2, стр. x1*2", "16стр34"),
            ("x2÷2", "9"),
            ("(x2/2)", "9"),
            ("(Х₃+3)А", "15а"),
            ("дом 17, корпус X₂/2", "17к9"),
            ("(x4:3)*3", "4"),
            ("(x5:3)/(x2-x5)", "5/3"),
            ("x5/3 дробь x2-x5", "5/3"),
            ("X3:2/X4", "6/4"),
            ("2х3+1", "25"),
            ("x2/2", "18/2"),
            ("X3 с дробным номером, стр. 2", "12/*стр2"),
            ("корпус X2-X3", "*к6"),
            ("Стройковская → (X2-X3)/(X8-2), стр. X5-3", "2/1стр8"),
        ] {
            assert_eq!(
                Formula::parse(text).unwrap().house(&v).as_deref(),
                Some(want),
                "{text}"
            );
        }
        for f in [
            "x2:0",
            "x1:2",
            "(3-4)",
            "99999999999999999*99999999999999999",
        ] {
            assert!(Formula::parse(f).unwrap().house(&v).is_none(), "{f}");
        }
        for f in ["*", "* корп. *", "(1+2", "3:)", "x0", "2**3", "()"] {
            assert!(Formula::parse(f).is_err(), "{f}");
        }
        assert_eq!(letters("Черноозерский", "пр-д")[1], 7);
        assert_eq!(letters("Менделеева", "ул")[1], 6);
    }

    #[test]
    fn formulas() {
        let f = Formula::parse(
            "1 + 3 * х2 − 4*x5 + «б»"
                .replace("«", "\"")
                .replace("»", "\"")
                .as_str(),
        )
        .unwrap();
        assert_eq!(f.normalized, "1 + 3*x2 - 4*x5 + \"б\"");
        assert!(f.house(&[1, 2, 3, 4, 5]).is_none());
        assert_eq!(
            Formula::parse("10 + 2*x1 + \"а\"")
                .unwrap()
                .house(&[3])
                .as_deref(),
            Some("16а")
        );
        assert!(Formula::parse("1*x0").is_err());
        assert!(Formula::parse("10+0*x2").unwrap().house(&[1]).is_none());
        let may = letters("9 Мая", "ул");
        assert_eq!(may[1], 6);
        let don = letters("5-й Донской", "проезд");
        assert_eq!((don[2], don[4]), (20, 11));
        for (formula, expected) in [
            ("дом X3+1, корп. X5+3", "21к14"),
            ("X3+1 / X5+3", "21/14"),
            ("12/3к2стр1", "12/3к2стр1"),
            ("21А, литера Б", "21алитб"),
            ("21 + \"к\"", "21к"),
            ("3*x1-x1+1", "35"),
        ] {
            assert_eq!(
                Formula::parse(formula).unwrap().house(&don).as_deref(),
                Some(expected),
                "{formula}"
            );
        }
    }
}
