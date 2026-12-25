//! Arithmetic. Written the way people and models write it, so `17.5% of 2,340`
//! and `6 × 7` work too.

/// Deep enough for any real sum, and shallow enough for a phone's small stack.
const MAX_DEPTH: u32 = 50;

pub fn evaluate(text: &str) -> Result<f64, String> {
    let text = text
        .replace(',', "")
        .replace(['×', '·'], "*")
        .replace('÷', "/")
        .replace(['−', '–'], "-")
        .replace("**", "^")
        .replace(" of ", "*");
    let mut p = Parser { rest: text.trim_end().trim_end_matches('='), depth: 0 };
    let value = p.sum()?;
    match p.peek() {
        Some(c) => Err(format!("Can’t read '{c}'. Use only numbers, + - * / ^ % and brackets.")),
        None if value.is_finite() => Ok(value),
        None => Err("The result isn’t a number. Is there a division by zero?".into()),
    }
}

struct Parser<'a> {
    rest: &'a str,
    depth: u32,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<char> {
        self.rest = self.rest.trim_start();
        self.rest.chars().next()
    }

    fn take(&mut self, c: char) -> bool {
        let next = self.peek() == Some(c);
        if next {
            self.rest = &self.rest[c.len_utf8()..];
        }
        next
    }

    fn sum(&mut self) -> Result<f64, String> {
        let mut value = self.product()?;
        loop {
            if self.take('+') {
                value += self.product()?;
            } else if self.take('-') {
                value -= self.product()?;
            } else {
                return Ok(value);
            }
        }
    }

    fn product(&mut self) -> Result<f64, String> {
        let mut value = self.sign()?;
        loop {
            if self.take('*') {
                value *= self.sign()?;
            } else if self.take('/') {
                value /= self.sign()?;
            } else if self.peek() == Some('(') {
                value *= self.sign()?;
            } else if self.take('%') {
                // "17 % 5" is a remainder, "17%" alone is a percentage.
                if self.peek().is_some_and(|c| c.is_ascii_digit() || c == '(') {
                    value %= self.sign()?;
                } else {
                    value /= 100.0;
                }
            } else {
                return Ok(value);
            }
        }
    }

    fn sign(&mut self) -> Result<f64, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("That is too long. Split it into smaller sums.".into());
        }
        let value = if self.take('-') {
            -self.sign()?
        } else if self.take('+') {
            self.sign()?
        } else {
            let base = self.atom()?;
            if self.take('^') { base.powf(self.sign()?) } else { base }
        };
        self.depth -= 1;
        Ok(value)
    }

    fn atom(&mut self) -> Result<f64, String> {
        if self.take('(') {
            let value = self.sum()?;
            return if self.take(')') { Ok(value) } else { Err("A bracket isn’t closed.".into()) };
        }
        self.peek();
        let end = self.rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(self.rest.len());
        let (number, rest) = self.rest.split_at(end);
        let value = number.parse().map_err(|_| "A number is missing or can’t be read.".to_owned())?;
        self.rest = rest;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::evaluate;

    #[test]
    fn follows_the_usual_order() {
        for (sum, answer) in [
            ("2 + 3 * 4", 14.0),
            ("(2 + 3) * 4", 20.0),
            ("2(3 + 4)", 14.0),
            ("10 - 4 - 3", 3.0),
            ("-2^2", -4.0),
            ("2^3^2", 512.0),
            ("2^-1", 0.5),
            ("300 / 4 * 6 =", 450.0),
        ] {
            assert_eq!(evaluate(sum), Ok(answer), "{sum}");
        }
    }

    #[test]
    fn percentages_and_everyday_notation() {
        for (sum, answer) in [
            ("17.5% of 2,340", 409.5),
            ("17.5% * 2340", 409.5),
            ("17 % 5", 2.0),
            ("50%", 0.5),
            ("6 × 7", 42.0),
            ("9 ÷ 3 − 1", 2.0),
        ] {
            assert!((evaluate(sum).unwrap() - answer).abs() < 1e-9, "{sum}");
        }
    }

    #[test]
    fn bad_input_is_an_error_and_never_a_crash() {
        for bad in [
            "",
            "1 +",
            "(1",
            "1)",
            "1 / 0",
            "x + 1",
            "1.2.3",
            "2 $ 3",
            &"(".repeat(100_000),
            &"-".repeat(100_000),
        ] {
            assert!(evaluate(bad).is_err());
        }
    }
}
