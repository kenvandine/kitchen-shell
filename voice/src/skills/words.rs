//! Hearing and saying things, shared by the skills.

/// A number at the start of `words`, as digits, and how many words it took.
pub fn number(words: &[&str]) -> Option<(String, usize)> {
    const SMALL: &[&str] = &[
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: &[&str] = &[
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let small = |w: &str| SMALL.iter().position(|s| *s == w).map(|i| i + 1);
    let tens = |w: &str| TENS.iter().position(|s| *s == w).map(|i| (i + 2) * 10);

    let first = *words.first()?;
    let (whole, used) = match words {
        ["half", "and", "half", ..] => return None,
        ["a", "couple", "of", ..] => return Some(("2".into(), 3)),
        ["a", "couple", ..] => return Some(("2".into(), 2)),
        ["a", "few", ..] => return Some(("a few".into(), 2)),
        ["half", "a", "dozen", ..] => return Some(("6".into(), 3)),
        ["a", "half", ..] => return Some(("1/2".into(), 2)),
        ["half", ..] => return Some(("1/2".into(), 1)),
        ["a" | "an", ..] => (1, 1),
        _ => {
            if first.starts_with(|c: char| c.is_ascii_digit())
                && first
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '.' | '/'))
            {
                return Some((first.to_string(), 1));
            } else if let Some(n) = small(first) {
                (n, 1)
            } else if let Some(t) = tens(first) {
                match words.get(1).and_then(|w| small(w)).filter(|n| *n < 10) {
                    Some(n) => (t + n, 2),
                    None => (t, 1),
                }
            } else {
                // "twenty-four"
                let (t, n) = first.split_once('-')?;
                (tens(t)? + small(n).filter(|n| *n < 10)?, 1)
            }
        }
    };
    Some((whole.to_string(), used))
}

pub fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// "eggs", "eggs and milk", "eggs, milk and bread".
pub fn join(items: &[String], conjunction: &str) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} {conjunction} {last}", rest.join(", ")),
    }
}
