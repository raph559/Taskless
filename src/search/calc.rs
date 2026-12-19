//! A calculator result is offered only for a complete arithmetic expression.
use std::{iter::Peekable, str::Chars};

pub(super) fn evaluate(input: &str, french: bool) -> Option<String> {
    if input.len() > 256 {
        return None;
    }
    let input = input.trim();
    let expression = match input.strip_prefix('=') {
        Some(explicit) => explicit,
        None if looks_like_date(input) => return None,
        None => input,
    };
    let mut parser = Parser {
        chars: expression.chars().peekable(),
        calculated: false,
    };
    let result = parser.expression(1, 0)?;
    (parser.calculated && parser.peek().is_none()).then(|| display(result.number, french))
}

// Keep dates available to file search. Spaces around an operator or a
// leading '=' disambiguate e.g. 12/10/24 when division was intended.
fn looks_like_date(input: &str) -> bool {
    let mut parts = input.split(if input.contains('/') { '/' } else { '-' });
    let (Some(a), Some(b), Some(c), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if ![a, b, c]
        .iter()
        .all(|s| s.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let part = |s: &str, max| s.len() <= 2 && s.parse::<u8>().is_ok_and(|n| (1..=max).contains(&n));
    (a.len() == 4 && part(b, 12) && part(c, 31))
        || (matches!(c.len(), 2 | 4)
            && ((part(a, 31) && part(b, 12)) || (part(a, 12) && part(b, 31))))
}

struct Parser<'a> {
    chars: Peekable<Chars<'a>>,
    calculated: bool,
}

struct Value {
    number: f64,
    // Only an entire percentage operand makes addition relative.
    percent: bool,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<char> {
        while self.chars.next_if(|c| c.is_whitespace()).is_some() {}
        self.chars.peek().copied()
    }

    fn operand(&mut self, depth: u8) -> Option<Value> {
        let token = self.peek()?;
        if matches!(token, '+' | '-' | '−') {
            self.chars.next();
            // Powers bind more tightly than a leading sign, as in -2^2.
            let mut value = self.expression(3, depth + 1)?;
            if token != '+' {
                value.number = -value.number;
            }
            return Some(value);
        }
        let mut value = if token == '(' {
            self.chars.next();
            let inner = self.expression(1, depth + 1)?;
            if self.peek()? != ')' {
                return None;
            }
            self.chars.next();
            inner
        } else {
            let mut literal = String::new();
            while let Some(c) = self
                .chars
                .next_if(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
            {
                literal.push(if c == ',' { '.' } else { c });
            }
            Value {
                number: literal.parse().ok()?,
                percent: false,
            }
        };
        if self.peek() == Some('%') {
            self.chars.next();
            self.calculated = true;
            value.number /= 100.;
            value.percent = true;
        }
        Some(value)
    }

    fn expression(&mut self, min_precedence: u8, depth: u8) -> Option<Value> {
        if depth >= 32 {
            return None;
        }
        let mut left = self.operand(depth)?;
        while let Some(op) = self.peek() {
            let precedence = match op {
                '+' | '-' | '−' => 1,
                '*' | '×' | '/' | '÷' => 2,
                '^' => 3,
                _ => break,
            };
            if precedence < min_precedence {
                break;
            }
            self.chars.next();
            // Only powers associate to the right, so 2^3^2 is 2^(3^2).
            let right = self.expression(precedence + u8::from(op != '^'), depth + 1)?;
            let (a, b) = (left.number, right.number);
            let number = match op {
                '+' | '-' | '−' => {
                    let delta = if right.percent { a * b } else { b };
                    let sum = if op == '+' { a + delta } else { a - delta };
                    // Cancel round-off left by sums like 0.1 + 0.2 - 0.3
                    // without rounding legitimately tiny inputs to zero.
                    if sum.abs() <= (a.abs() * (4. * f64::EPSILON)).min(1e-12) {
                        0.
                    } else {
                        sum
                    }
                }
                '*' | '×' => a * b,
                '/' | '÷' => a / b,
                '^' => a.powf(b),
                _ => unreachable!(),
            };
            if !number.is_finite() {
                return None;
            }
            self.calculated = true;
            left = Value {
                number,
                percent: false,
            };
        }
        Some(left)
    }
}

fn display(n: f64, french: bool) -> String {
    fn trim(s: &str) -> &str {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.')
        } else {
            s
        }
    }
    if n == 0. {
        return "0".into();
    }
    let text = if (1e-8..1e16).contains(&n.abs()) {
        let decimals = (11. - n.abs().log10().floor()).max(0.) as usize;
        trim(&format!("{n:.decimals$}")).to_owned()
    } else {
        let scientific = format!("{n:.11e}");
        let (mantissa, exponent) = scientific.split_once('e').unwrap();
        format!("{}e{exponent}", trim(mantissa))
    };
    if french { text.replace('.', ",") } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_powers_and_signs() {
        for (input, expected) in [
            ("= 2 + 3 × (4 − 1) ÷ 2", "6.5"),
            ("12 / 3 * 2 - 4 - 1", "3"),
            ("12/2-10", "-4"),
            ("-2^2", "-4"),
            ("(-2)^2", "4"),
            ("2^-3", "0.125"),
            ("2^3^2", "512"),
            ("5 - -2", "7"),
            ("+(9^.5)", "3"),
        ] {
            assert_eq!(evaluate(input, false).as_deref(), Some(expected), "{input}");
        }
    }

    #[test]
    fn relative_percentages_and_fractions() {
        for (input, expected) in [
            ("10%", "0.1"),
            ("200 + 10%", "220"),
            ("200 - 10%", "180"),
            ("200 + 10% + 10%", "242"),
            ("200 + (5 + 5)%", "220"),
            ("200 * 10%", "20"),
            ("200 ÷ 10%", "2000"),
            ("200 + 50 * 10%", "205"),
        ] {
            assert_eq!(evaluate(input, false).as_deref(), Some(expected), "{input}");
        }
    }

    #[test]
    fn readable_results_in_either_locale() {
        assert_eq!(evaluate(" 0,1 + .2 ", true).as_deref(), Some("0,3"));
        assert_eq!(evaluate("0.1 + ,2", false).as_deref(), Some("0.3"));
        assert_eq!(evaluate("0.1+0.2-0.3", false).as_deref(), Some("0"));
        assert_eq!(evaluate("0.3-0.2-0.1", false).as_deref(), Some("0"));
        assert_eq!(evaluate("-0/2", false).as_deref(), Some("0"));
        assert_eq!(evaluate("1/3", false).as_deref(), Some("0.333333333333"));
        assert_eq!(evaluate("10^-15", false).as_deref(), Some("1e-15"));
        assert_eq!(evaluate("1.5*10^42", true).as_deref(), Some("1,5e42"));
        assert_eq!(evaluate("10^12", true).as_deref(), Some("1000000000000"));
    }

    #[test]
    fn searches_and_incomplete_expressions_do_not_get_a_result() {
        for input in [
            "",
            "=",
            "123",
            "-3,14",
            "(+1)",
            "Taskless",
            "1+2.pdf",
            "C:/1/2",
            "2026-12-19",
            "19/12/2026",
            "12/19/26",
            "1+2 3",
            "2(3)",
            "1+",
            "1,,2+3",
            "(1+2",
            "1+2)",
            "2%%",
            "2**3",
        ] {
            assert_eq!(evaluate(input, false), None, "{input}");
        }
        assert_eq!(evaluate("=12/10/24", false).as_deref(), Some("0.05"));
    }

    #[test]
    fn non_finite_and_excessive_expressions_are_rejected() {
        for input in ["1/0", "0÷0", "(-2)^0.5", "10^1000", "(10^1000)^0"] {
            assert_eq!(evaluate(input, false), None, "{input}");
        }
        assert_eq!(evaluate(&format!("{}1", "1+".repeat(128)), false), None);
        assert_eq!(evaluate(&format!("{}1", "2^".repeat(40)), false), None);
        assert_eq!(evaluate(&format!("{}1+1", "-".repeat(40)), false), None);
    }
}
