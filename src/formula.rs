use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};

static TERM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([+-]?[0-9]+)(?:\*x([0-9]+))?$").unwrap());
static SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)["“”']([а-яa-z])["“”']$"#).unwrap());

pub struct Formula {
    constant: i64,
    coefficients: BTreeMap<usize, i64>,
    suffix: String,
    pub normalized: String,
}

impl Formula {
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

pub fn letters(name: &str) -> Box<[u8]> {
    name.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            'а'..='е' => Some((c as u32 - 'а' as u32 + 1) as u8),
            'ё' => Some(7),
            'ж'..='я' => Some((c as u32 - 'а' as u32 + 2) as u8),
            '0'..='9' => Some(c as u8 - b'0'),
            _ => None,
        })
        .collect()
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
        assert_eq!(
            &*letters("1-й Нагатинский"),
            &[1, 11, 15, 1, 4, 1, 20, 10, 15, 19, 12, 10, 11]
        );
    }
}
