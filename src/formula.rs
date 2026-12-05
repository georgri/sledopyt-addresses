use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};

static TERM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([+-]?[0-9]+)(?:\*x([0-9]+))?$").unwrap());
static SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)["“”']([а-яёa-z])["“”']$"#).unwrap());

struct NumberExpr {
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
            .filter(|c| !c.is_ascii_whitespace())
            .map(|c| match c {
                '−' | '—' | '–' => '-',
                'х' | 'Х' | 'X' => 'x',
                other => other,
            })
            .collect();
        let (expr, suffix) = if let Some(cap) = SUFFIX.captures(&text) {
            let prefix = &text[..cap.get(0).unwrap().start()];
            (
                prefix.strip_suffix('+').unwrap_or(prefix),
                cap[1].to_lowercase(),
            )
        } else {
            (text.as_str(), String::new())
        };
        ensure!(!expr.is_empty(), "formula has no numeric part");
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
            constant,
            coefficients,
            suffix,
            normalized,
        })
    }

    pub fn house(&self, letters: &[u8]) -> Option<String> {
        let mut n = self.constant;
        for (&index, &coefficient) in &self.coefficients {
            n = n.checked_add(coefficient.checked_mul(i64::from(*letters.get(index - 1)?))?)?;
        }
        (n > 0).then(|| format!("{n}{}", self.suffix))
    }
}

pub fn letters(name: &str, kind: &str) -> Box<[u8]> {
    crate::numerals::spoken(name, kind)
        .chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            'а'..='е' => Some((c as u32 - 'а' as u32 + 1) as u8),
            'ё' => Some(7),
            'ж'..='я' => Some((c as u32 - 'а' as u32 + 2) as u8),
            _ => None,
        })
        .collect()
}

static PART: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)/|корпус|корп\.?|к\.?|строение|стр\.?|сооружение|соор\.?|литера|лит\.?|с\.?")
        .unwrap()
});
static LITERAL_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^([0-9]+)([а-яёa-z])$").unwrap());

pub struct Formula {
    base: NumberExpr,
    parts: Vec<(&'static str, Operand)>,
    pub normalized: String,
}
enum Operand {
    Expr(NumberExpr),
    Letter(String),
}

fn operand(s: &str, marker: &str) -> Result<Operand> {
    let s = s.trim().trim_end_matches(',').trim();
    let s = s
        .strip_prefix('(')
        .and_then(|v| v.strip_suffix(')'))
        .unwrap_or(s);
    if marker == "лит" {
        let v = s.trim_matches(['"', '“', '”', '\'']).to_lowercase();
        if v == "*" || (v.chars().count() == 1 && v.chars().all(char::is_alphabetic)) {
            return Ok(Operand::Letter(v));
        }
    }
    let expanded;
    let s = if let Some(c) = LITERAL_SUFFIX.captures(s) {
        expanded = format!("{} + \"{}\"", &c[1], &c[2]);
        &expanded
    } else {
        s
    };
    Ok(Operand::Expr(NumberExpr::parse(s)?))
}
impl Formula {
    pub fn parse(raw: &str) -> Result<Self> {
        let lower = raw.trim().trim_end_matches(['.', ';']).to_lowercase();
        let lower = lower
            .replace("с литерой", "литера")
            .replace("с литерою", "литера");
        static ANY_LETTER: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)(?:литера|лит\.?)\s*(,|$)").unwrap());
        let lower = ANY_LETTER.replace_all(&lower, "литера *$1");
        let text = lower
            .strip_prefix("дом")
            .or_else(|| lower.strip_prefix("д."))
            .unwrap_or(&lower)
            .trim();
        let mut segments = Vec::new();
        let mut start = 0;
        let mut marker = "";
        for mat in PART.find_iter(text) {
            // A quoted suffix, or a terminal letter in a literal such as 21К, is part of the number.
            let before = &text[..mat.start()];
            let after = &text[mat.end()..];
            if before.ends_with(['"', '“', '”', '\''])
                || (matches!(mat.as_str(), "к" | "с")
                    && after.trim().chars().next().is_none_or(|c| {
                        !c.is_ascii_digit() && !matches!(c, 'x' | 'х' | '+' | '-' | '(')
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
        let Operand::Expr(base) = operand(segments[0].1, "")? else {
            unreachable!()
        };
        let mut normalized = base.normalized.clone();
        let mut parts = Vec::new();
        for &(marker, s) in &segments[1..] {
            let value = operand(s, marker)?;
            let n = match &value {
                Operand::Expr(e) => &e.normalized,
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
        Ok(Self {
            base,
            parts,
            normalized,
        })
    }
    pub fn house(&self, letters: &[u8]) -> Option<String> {
        let mut addr = self.base.house(letters)?;
        for (marker, v) in &self.parts {
            addr.push_str(marker);
            match v {
                Operand::Expr(e) => addr.push_str(&e.house(letters)?),
                Operand::Letter(l) => addr.push_str(l),
            }
        }
        Some(addr)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
