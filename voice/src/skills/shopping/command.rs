//! Turning "add two cartons of milk and some bread to the shopping list"
//! into something to do. Patterns rather than a language model: instant,
//! predictable, and easy to extend with the next phrase someone tries.

use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Add(Vec<NewItem>),
    CheckOff(Vec<String>),
    Remove(Vec<String>),
    /// Read out what is still to buy.
    Read,
    /// Is this on the list?
    Ask(String),
    ClearBought,
    ClearAll,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewItem {
    pub name: String,
    /// Free text such as "2 cartons"; empty if none was given.
    pub quantity: String,
}

#[derive(Clone, Copy)]
enum Kind {
    Add,
    CheckOff,
    Remove,
    Read,
    Ask,
    ClearBought,
    ClearAll,
}

/// Tried in order, so the specific ones come first. LIST stands for the
/// ways to name the list; group 1 is the items.
const PATTERNS: &[(Kind, &str)] = &[
    (
        Kind::ClearBought,
        r"(?:clear|remove|delete)(?: out)?(?: all)?(?: of)?(?: the)? (?:bought|checked(?: off)?|completed|purchased|finished)(?: items| things| stuff| ones)?(?: (?:from|off|on) LIST)?",
    ),
    (
        Kind::ClearAll,
        r"(?:clear|empty|wipe|erase|delete)(?: out)? LIST",
    ),
    (
        Kind::ClearAll,
        r"(?:clear|remove|delete) (?:everything|all(?: of)?(?: the)? items)(?: (?:from|off|on) LIST)?",
    ),
    (
        Kind::Read,
        r"(?:what's|whats|what is|what do (?:we|i) have|what have (?:we|i) got)(?: left)? on LIST",
    ),
    (
        Kind::Read,
        r"(?:read|show|tell|give)(?: (?:me|us))?(?: out)? (?:what's on )?LIST(?: out)?(?: to (?:me|us))?",
    ),
    (
        Kind::Read,
        r"what do (?:we|i) (?:need|have)(?: to (?:buy|get|pick up))?(?: (?:from|at) the (?:store|shop|supermarket))?",
    ),
    (
        Kind::Ask,
        r"(?:is|are)(?: there)?(?: any)? (.+?)(?: already)? on LIST",
    ),
    (
        Kind::Ask,
        r"do (?:we|i) (?:need|have)(?: any)? (.+?)(?: on LIST)?",
    ),
    (
        Kind::CheckOff,
        r"(?:check|tick|cross|mark) off (.+?)(?: (?:from|on|off) LIST)?",
    ),
    (
        Kind::CheckOff,
        r"(?:check|tick|cross|mark) (.+?) off(?:(?: of| from| on)? LIST)?",
    ),
    (
        Kind::CheckOff,
        r"mark (.+?)(?: as)? (?:bought|done|purchased|checked|complete|completed)",
    ),
    (
        Kind::CheckOff,
        r"(?:i|we|i've|we've)(?: have)?(?: already)? (?:got|bought|picked up|grabbed) (.+)",
    ),
    (
        Kind::Remove,
        r"(?:remove|delete|take|drop|scratch) (.+?) (?:from|off|off of) LIST",
    ),
    (Kind::Remove, r"(?:remove|delete) (.+)"),
    (Kind::Remove, r"take off (.+)"),
    (Kind::Remove, r"take (.+) off"),
    (
        Kind::Remove,
        r"(?:we|i) don't need(?: any)?(?: more)? (.+?)(?: any ?more)?",
    ),
    // "at" and "had" are how "add" gets misheard; with the list named at
    // the end there's no doubt about what was meant.
    (
        Kind::Add,
        r"(?:add|at|had|ad|put|stick|write|get) (.+?) (?:to|on|onto|in|into) LIST",
    ),
    (Kind::Add, r"add to LIST,? (.+)"),
    (Kind::Add, r"add (.+)"),
    (
        Kind::Add,
        r"(?:we|i)(?: also)? need(?: to (?:buy|get|pick up))? (.+)",
    ),
    (
        Kind::Add,
        r"(?:we're|we are|i'm|i am)(?: almost| nearly| all)? (?:out of|running low on|low on) (.+)",
    ),
    (Kind::Add, r"(?:we|i)(?:'ve| have)? (?:ran|run) out of (.+)"),
    (Kind::Add, r"(?:buy|pick up) (.+)"),
];

const LIST: &str = r"(?:(?:the|my|our|a) )?(?:(?:shopping|grocery|groceries) )?list";

static COMPILED: LazyLock<Vec<(Kind, Regex)>> = LazyLock::new(|| {
    PATTERNS
        .iter()
        .map(|(kind, p)| {
            let p = format!("^(?:{})$", p.replace("LIST", LIST));
            (*kind, Regex::new(&p).expect("patterns are valid"))
        })
        .collect()
});

pub fn parse(said: &str) -> Option<Command> {
    let (kind, captures) = COMPILED
        .iter()
        .find_map(|(kind, re)| re.captures(said).map(|c| (*kind, c)))?;
    let items = captures
        .get(1)
        .map(|m| split_items(m.as_str()))
        .unwrap_or_default();
    let names = || -> Vec<String> { items.iter().map(|i| new_item(i).name).collect() };
    let command = match kind {
        Kind::Read => return Some(Command::Read),
        Kind::ClearBought => return Some(Command::ClearBought),
        Kind::ClearAll => return Some(Command::ClearAll),
        Kind::Ask => Command::Ask(new_item(captures.get(1)?.as_str()).name),
        Kind::CheckOff => Command::CheckOff(names()),
        Kind::Remove => Command::Remove(names()),
        Kind::Add => {
            // "We need to talk" isn't about groceries.
            if items.first().is_some_and(|i| i.starts_with("to ")) {
                return None;
            }
            Command::Add(items.iter().map(|i| new_item(i)).collect())
        }
    };
    let empty = match &command {
        Command::Add(items) => items.is_empty() || items.iter().any(|i| i.name.is_empty()),
        Command::CheckOff(names) | Command::Remove(names) => {
            names.is_empty() || names.iter().any(String::is_empty)
        }
        Command::Ask(name) => name.is_empty(),
        _ => false,
    };
    (!empty).then_some(command)
}

/// Things with an "and" in the middle that are still one thing to buy.
const ONE_THING: &[&str] = &[
    "half and half",
    "mac and cheese",
    "macaroni and cheese",
    "salt and vinegar",
    "sweet and sour",
    "pork and beans",
    "cookies and cream",
    "oil and vinegar dressing",
    "black and white cookies",
    "sour cream and onion",
];

pub(super) fn split_items(s: &str) -> Vec<String> {
    let mut s = s.replace(" & ", " and ");
    for phrase in ONE_THING {
        s = s.replace(phrase, &phrase.replace(" and ", "\0"));
    }
    s.replace(',', " and ")
        .split(" and ")
        .map(|item| {
            let item = item.trim().replace('\0', " and ");
            // "milk, and also some bread": the list words around the item.
            let item = item.strip_prefix("and ").unwrap_or(&item);
            let item = item.strip_prefix("also ").unwrap_or(item);
            item.trim().to_string()
        })
        .filter(|item| !item.is_empty() && item != "and")
        .collect()
}

const UNITS: &[&str] = &[
    "bag",
    "bags",
    "bar",
    "bars",
    "block",
    "blocks",
    "bottle",
    "bottles",
    "box",
    "boxes",
    "bunch",
    "bunches",
    "can",
    "cans",
    "carton",
    "cartons",
    "case",
    "cases",
    "clove",
    "cloves",
    "container",
    "containers",
    "cup",
    "cups",
    "dozen",
    "gallon",
    "gallons",
    "gram",
    "grams",
    "head",
    "heads",
    "jar",
    "jars",
    "jug",
    "jugs",
    "kilo",
    "kilos",
    "kilogram",
    "kilograms",
    "liter",
    "liters",
    "litre",
    "litres",
    "loaf",
    "loaves",
    "ounce",
    "ounces",
    "pack",
    "packs",
    "package",
    "packages",
    "packet",
    "packets",
    "piece",
    "pieces",
    "pint",
    "pints",
    "pound",
    "pounds",
    "quart",
    "quarts",
    "roll",
    "rolls",
    "six-pack",
    "slice",
    "slices",
    "stick",
    "sticks",
    "tin",
    "tins",
    "tub",
    "tubs",
    "tube",
    "tubes",
];

fn is_unit(word: &str) -> bool {
    UNITS.contains(&word)
}

/// Split an item into its quantity and name: "two cartons of milk" is
/// "2 cartons" of "Milk", and "a loaf of bread" is "1 loaf" of "Bread".
fn new_item(s: &str) -> NewItem {
    let words: Vec<&str> = s.split_whitespace().collect();
    let mut at = 0;
    while at < words.len() && matches!(words[at], "the" | "some" | "any" | "more" | "another") {
        at += 1;
    }
    let words = &words[at..];
    let item = |quantity: String, name: &[&str]| NewItem {
        name: capitalize(&name.join(" ")),
        quantity,
    };

    // "two percent milk" is a kind of milk, not two of anything.
    if words.len() > 2 && words[1] == "percent" {
        if let Some((n, 1)) = number(words) {
            let mut name = vec![format!("{n}%")];
            name.extend(words[2..].iter().map(|w| w.to_string()));
            return NewItem {
                name: name.join(" "),
                quantity: String::new(),
            };
        }
    }
    let Some((n, used)) = number(words) else {
        return match words {
            // "bag of chips", without the "a".
            [unit, "of", name @ ..] if is_unit(unit) && !name.is_empty() => {
                item(format!("1 {unit}"), name)
            }
            _ => item(String::new(), words),
        };
    };
    let rest = &words[used..];
    match rest {
        // Just a number, or "7 up": not a quantity after all.
        [] | ["up"] => item(String::new(), words),
        ["dozen", name @ ..] if !name.is_empty() => {
            let name = name.strip_prefix(&["of"]).unwrap_or(name);
            item(format!("{n} dozen"), name)
        }
        [unit, "of", name @ ..] if is_unit(unit) && !name.is_empty() => {
            item(format!("{n} {unit}"), name)
        }
        // "half a pound of butter"
        ["a" | "an", unit, "of", name @ ..] if is_unit(unit) && !name.is_empty() => {
            item(format!("{n} {unit}"), name)
        }
        // Small, medium: "two large bags of ice"
        [size, unit, "of", name @ ..] if is_unit(unit) && !name.is_empty() => {
            item(format!("{n} {size} {unit}"), name)
        }
        // "a lemon": one is what you'd get anyway.
        name if used == 1 && matches!(words[0], "a" | "an") => item(String::new(), name),
        name => item(n, name),
    }
}

/// A number at the start of `words`, as digits, and how many words it took.
fn number(words: &[&str]) -> Option<(String, usize)> {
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

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// How to say an item: "2 cartons of milk", "3 lemons", "eggs".
pub fn describe(name: &str, quantity: &str) -> String {
    let name = spoken(name);
    // Written "1/2 pound", said "half a pound".
    let quantity = match quantity.trim().strip_prefix("1/2") {
        Some(rest) => format!("half a{rest}"),
        None => quantity.trim().to_string(),
    };
    match quantity.split_whitespace().last() {
        None => name,
        Some("dozen") => format!("{quantity} {name}"),
        Some(unit) if is_unit(unit) => format!("{quantity} of {name}"),
        Some(n) if n.chars().all(|c| c.is_ascii_digit()) => format!("{quantity} {name}"),
        Some("few" | "a") => format!("{quantity} {name}"),
        Some(_) => format!("{name}, {quantity}"),
    }
}

/// An item's name mid-sentence: lower case, unless it looks like it's
/// capitalized for a reason ("BBQ sauce", "Dr Pepper").
fn spoken(name: &str) -> String {
    let deliberate = name.chars().skip(1).any(char::is_uppercase);
    if deliberate {
        name.to_string()
    } else {
        name.to_lowercase()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn add(items: &[(&str, &str)]) -> Option<Command> {
        Some(Command::Add(
            items
                .iter()
                .map(|(quantity, name)| NewItem {
                    name: name.to_string(),
                    quantity: quantity.to_string(),
                })
                .collect(),
        ))
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn adding() {
        for said in [
            "add milk",
            "add milk to the shopping list",
            "add some milk to my grocery list",
            "put milk on the list",
            "at milk to the shopping list",
            "add to the shopping list, milk",
            "we need milk",
            "we need to buy milk",
            "we need some more milk",
            "we're out of milk",
            "we are running low on milk",
            "i ran out of milk",
            "buy milk",
        ] {
            assert_eq!(parse(said), add(&[("", "Milk")]), "{said:?}");
        }
    }

    #[test]
    fn several_items() {
        let three = add(&[("", "Eggs"), ("", "Milk"), ("", "Bread")]);
        assert_eq!(parse("add eggs, milk, and bread to the list"), three);
        assert_eq!(parse("add eggs, milk and bread to the list"), three);
        assert_eq!(parse("add eggs and milk and some bread"), three);
        assert_eq!(
            parse("add mac and cheese and half and half"),
            add(&[("", "Mac and cheese"), ("", "Half and half")])
        );
    }

    #[test]
    fn quantities() {
        for (said, quantity, name) in [
            ("two cartons of milk", "2 cartons", "Milk"),
            ("2 cartons of milk", "2 cartons", "Milk"),
            ("a loaf of bread", "1 loaf", "Bread"),
            ("bag of chips", "1 bag", "Chips"),
            ("a dozen eggs", "1 dozen", "Eggs"),
            ("two dozen eggs", "2 dozen", "Eggs"),
            ("half a dozen eggs", "6", "Eggs"),
            ("half a pound of butter", "1/2 pound", "Butter"),
            ("1.5 pounds of ground beef", "1.5 pounds", "Ground beef"),
            (
                "twenty four rolls of toilet paper",
                "24 rolls",
                "Toilet paper",
            ),
            ("twenty-four eggs", "24", "Eggs"),
            ("two large bags of ice", "2 large bags", "Ice"),
            ("a couple of lemons", "2", "Lemons"),
            ("three lemons", "3", "Lemons"),
            ("a lemon", "", "Lemon"),
            ("two percent milk", "", "2% milk"),
            ("2% milk", "", "2% milk"),
            ("7 up", "", "7 up"),
            ("half and half", "", "Half and half"),
            ("can opener", "", "Can opener"),
        ] {
            assert_eq!(
                parse(&format!("add {said} to the shopping list")),
                add(&[(quantity, name)]),
                "{said:?}"
            );
        }
    }

    #[test]
    fn checking_off_and_removing() {
        for said in [
            "check off milk",
            "check off the milk",
            "check milk off the list",
            "check milk off",
            "cross milk off my shopping list",
            "mark milk as bought",
            "mark milk done",
            "i got the milk",
            "we bought milk",
            "i've got milk",
        ] {
            assert_eq!(
                parse(said),
                Some(Command::CheckOff(names(&["Milk"]))),
                "{said:?}"
            );
        }
        for said in [
            "remove milk",
            "remove the milk from the shopping list",
            "delete milk from the list",
            "take milk off the list",
            "take milk off of the list",
            "we don't need milk",
            "we don't need milk anymore",
        ] {
            assert_eq!(
                parse(said),
                Some(Command::Remove(names(&["Milk"]))),
                "{said:?}"
            );
        }
        assert_eq!(
            parse("remove milk and eggs from the list"),
            Some(Command::Remove(names(&["Milk", "Eggs"])))
        );
    }

    #[test]
    fn reading_and_asking() {
        for said in [
            "what's on the shopping list",
            "what is on my list",
            "what's left on the list",
            "read the shopping list",
            "read me the grocery list",
            "what do we need",
            "what do we need to get from the store",
        ] {
            assert_eq!(parse(said), Some(Command::Read), "{said:?}");
        }
        for said in [
            "is milk on the list",
            "is there any milk on the shopping list",
            "do we need milk",
            "do we have milk on the list",
        ] {
            assert_eq!(parse(said), Some(Command::Ask("Milk".into())), "{said:?}");
        }
    }

    #[test]
    fn clearing() {
        for said in [
            "clear the bought items",
            "remove checked off items from the list",
            "clear all the checked items",
            "delete the completed items",
        ] {
            assert_eq!(parse(said), Some(Command::ClearBought), "{said:?}");
        }
        for said in [
            "clear the shopping list",
            "empty the list",
            "remove everything from the list",
            "delete all the items",
        ] {
            assert_eq!(parse(said), Some(Command::ClearAll), "{said:?}");
        }
    }

    #[test]
    fn not_about_shopping() {
        for said in [
            "",
            "set a timer for ten minutes",
            "what time is it",
            "we need to talk",
            "add",
            "turn on the lights",
        ] {
            assert_eq!(parse(said), None, "{said:?}");
        }
    }

    #[test]
    fn describing() {
        for (name, quantity, want) in [
            ("Milk", "2 cartons", "2 cartons of milk"),
            ("Eggs", "1 dozen", "1 dozen eggs"),
            ("Lemons", "3", "3 lemons"),
            ("Butter", "1/2 pound", "half a pound of butter"),
            ("Watermelon", "1/2", "half a watermelon"),
            ("Eggs", "", "eggs"),
            ("BBQ sauce", "", "BBQ sauce"),
            ("Cheese", "the good kind", "cheese, the good kind"),
        ] {
            assert_eq!(describe(name, quantity), want);
        }
        assert_eq!(join(&names(&["a", "b", "c"]), "and"), "a, b and c");
    }
}
