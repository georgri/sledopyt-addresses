// Expressions are compiled once and evaluated for each street. Keep fractions exact
// until the entire component has been evaluated: (3 : 2) * 2 is a valid house.
use anyhow::{Result, bail, ensure};

#[derive(Debug)]
pub(crate) enum Expr {
    Number(i64),
    Letter(usize),
    Length,
    Minus(Box<Expr>),
    Binary(char, Box<Expr>, Box<Expr>),
}

#[derive(Clone, Copy)]
struct Ratio(i128, i128);

impl Ratio {
    fn new(n: i128, d: i128) -> Option<Self> {
        if d == 0 {
            return None;
        }
        let (mut a, mut b) = (n.checked_abs()?, d.checked_abs()?);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let g = if d < 0 { -a } else { a };
        Some(Self(n / g, d / g))
    }

    fn apply(self, op: char, rhs: Self) -> Option<Self> {
        let Self(a, b) = self;
        let Self(c, d) = rhs;
        match op {
            '+' => Self::new(
                a.checked_mul(d)?.checked_add(c.checked_mul(b)?)?,
                b.checked_mul(d)?,
            ),
            '-' => Self::new(
                a.checked_mul(d)?.checked_sub(c.checked_mul(b)?)?,
                b.checked_mul(d)?,
            ),
            '*' => Self::new(a.checked_mul(c)?, b.checked_mul(d)?),
            _ => Self::new(a.checked_mul(d)?, b.checked_mul(c)?),
        }
    }
}

impl Expr {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        ensure!(text.len() <= 256, "expression is too long");
        let mut p = Parser {
            input: text.as_bytes(),
            pos: 0,
        };
        let node = p.expression(0)?;
        ensure!(p.pos == p.input.len(), "unexpected token");
        Ok(node)
    }
    fn value(&self, letters: &[u8], count: usize) -> Option<Ratio> {
        match self {
            Self::Length => Some(Ratio(i128::try_from(count).ok()?, 1)),
            Self::Number(n) => Some(Ratio(i128::from(*n), 1)),
            Self::Letter(i) => Some(Ratio(i128::from(*letters.get(*i)?), 1)),
            Self::Minus(x) => {
                let Ratio(a, b) = x.value(letters, count)?;
                Some(Ratio(a.checked_neg()?, b))
            }
            Self::Binary(op, l, r) => l
                .value(letters, count)?
                .apply(*op, r.value(letters, count)?),
        }
    }
    pub(crate) fn positive(&self, letters: &[u8], count: usize) -> Option<i64> {
        let Ratio(a, b) = self.value(letters, count)?;
        (b == 1 && a > 0).then(|| i64::try_from(a).ok()).flatten()
    }
}

struct Parser<'a> {
    input: &'a [u8],
    pos: usize,
}
impl Parser<'_> {
    fn peek(&self) -> u8 {
        self.input.get(self.pos).copied().unwrap_or(0)
    }
    fn digits(&mut self) -> Result<&str> {
        let start = self.pos;
        while self.peek().is_ascii_digit() {
            self.pos += 1;
        }
        ensure!(self.pos > start, "expected digits");
        Ok(std::str::from_utf8(&self.input[start..self.pos])?)
    }
    fn expression(&mut self, min: u8) -> Result<Expr> {
        let mut left = match self.peek() {
            b'+' | b'-' => {
                let minus = self.peek() == b'-';
                self.pos += 1;
                let x = self.expression(3)?;
                if minus { Expr::Minus(Box::new(x)) } else { x }
            }
            b'(' => {
                self.pos += 1;
                let x = self.expression(0)?;
                ensure!(self.peek() == b')', "missing closing parenthesis");
                self.pos += 1;
                x
            }
            b'n' => {
                self.pos += 1;
                Expr::Length
            }
            b'x' => {
                self.pos += 1;
                let i: usize = self.digits()?.parse()?;
                ensure!(i > 0, "letter indices start at one");
                Expr::Letter(i - 1)
            }
            b'0'..=b'9' => Expr::Number(self.digits()?.parse()?),
            _ => bail!("expected a number, xN or parentheses"),
        };
        loop {
            let op = self.peek();
            let prec = match op {
                b'+' | b'-' => 1,
                b'*' | b':' | b'/' => 2,
                _ => break,
            };
            if prec < min {
                break;
            }
            self.pos += 1;
            let right = self.expression(prec + 1)?;
            left = Expr::Binary(char::from(op), Box::new(left), Box::new(right));
        }
        Ok(left)
    }
}
