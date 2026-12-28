//! Managing the shopping list in the homelab.

mod client;
mod command;

use super::words::join;
use super::{Reply, Skill, Utterance};
use client::{Client, Error, Item, Outcome};
use command::{describe, Command, NewItem};
use std::collections::VecDeque;

/// More than this and nobody is still listening.
const READ_AT_MOST: usize = 10;

pub struct Shopping {
    client: Option<Client>,
    question: Option<Question>,
}

/// What we asked and are waiting to hear about.
enum Question {
    ClearAll,
    Which {
        action: Action,
        /// Names that matched several items, with those items. The first
        /// is the one being asked about.
        unclear: VecDeque<Vec<Item>>,
    },
}

#[derive(Clone, Copy)]
enum Action {
    CheckOff,
    Remove,
}

impl Shopping {
    /// `url` is the shopping list app's base URL, if one is configured.
    pub fn new(url: Option<&str>, ignore_tls_errors: bool) -> Self {
        Shopping {
            client: url.map(|url| Client::new(url, ignore_tls_errors)),
            question: None,
        }
    }

    fn run(&mut self, client: &Client, command: Command) -> Result<Reply, Error> {
        Ok(match command {
            Command::Add(items) => add(client, &items)?,
            Command::Read => read(&client.to_buy()?),
            Command::Ask(name) => ask(client, &name)?,
            Command::CheckOff(names) => self.act(client, Action::CheckOff, &names)?,
            Command::Remove(names) => self.act(client, Action::Remove, &names)?,
            Command::ClearBought => Reply::say(match client.clear_bought()? {
                0 => "There was nothing checked off.".to_string(),
                1 => "Cleared 1 bought item.".to_string(),
                n => format!("Cleared {n} bought items."),
            }),
            Command::ClearAll => {
                self.question = Some(Question::ClearAll);
                Reply::ask("Remove everything from the shopping list?")
            }
        })
    }

    /// Check off or remove items by name, asking when a name is unclear.
    fn act(&mut self, client: &Client, action: Action, names: &[String]) -> Result<Reply, Error> {
        let mut done = Vec::new();
        let mut missing = Vec::new();
        let mut unclear = VecDeque::new();
        for name in names {
            let mut found = client.find(name)?;
            if matches!(action, Action::CheckOff) {
                found.retain(|item| !item.checked);
            }
            // "milk" means the milk, even with oat milk on the list too.
            if let Some(exact) = found.iter().position(|i| same_thing(&i.name, name)) {
                found = vec![found.swap_remove(exact)];
            }
            match found.as_slice() {
                [] => missing.push(describe(name, "")),
                [item] => {
                    action.apply(client, item)?;
                    done.push(describe(&item.name, ""));
                }
                _ => unclear.push_back(found),
            }
        }
        let mut said = Vec::new();
        if !done.is_empty() {
            said.push(action.done(&done));
        }
        if !missing.is_empty() {
            said.push(format!(
                "I didn't find {} on the list.",
                join(&missing, "or")
            ));
        }
        Ok(self.ask_which(action, unclear, said))
    }

    /// Finish a reply with the next question, if there is one.
    fn ask_which(
        &mut self,
        action: Action,
        unclear: VecDeque<Vec<Item>>,
        mut said: Vec<String>,
    ) -> Reply {
        let Some(items) = unclear.front() else {
            return Reply::say(said.join(" "));
        };
        let names: Vec<String> = items.iter().map(|i| describe(&i.name, "")).collect();
        said.push(format!("Which one: {}?", join(&names, "or")));
        self.question = Some(Question::Which { action, unclear });
        Reply::ask(said.join(" "))
    }

    fn settle(
        &mut self,
        client: &Client,
        question: Question,
        said: &str,
    ) -> Option<Result<Reply, Error>> {
        match question {
            Question::ClearAll => match said.trim_end_matches(',') {
                s if yes(s) => Some(client.clear_all().map(|_| Reply::say("The list is empty."))),
                s if no(s) => Some(Ok(Reply::say("Okay, I left it alone."))),
                _ => None,
            },
            Question::Which {
                action,
                mut unclear,
            } => {
                let picked = pick(unclear.front()?, said);
                if picked.is_empty() {
                    if !no(said) {
                        return None;
                    }
                    unclear.pop_front();
                    return Some(Ok(match unclear.is_empty() {
                        true => Reply::say("Okay."),
                        false => self.ask_which(action, unclear, vec![]),
                    }));
                }
                let mut done = Vec::new();
                for item in &picked {
                    if let Err(e) = action.apply(client, item) {
                        return Some(Err(e));
                    }
                    done.push(describe(&item.name, ""));
                }
                unclear.pop_front();
                Some(Ok(self.ask_which(
                    action,
                    unclear,
                    vec![action.done(&done)],
                )))
            }
        }
    }
}

impl Skill for Shopping {
    fn handle(&mut self, said: &Utterance) -> Option<Reply> {
        let command = command::parse(said.as_str())?;
        let Some(client) = self.client.take() else {
            return Some(Reply::say("The shopping list isn't set up yet."));
        };
        let result = self.run(&client, command);
        self.client = Some(client);
        Some(result.unwrap_or_else(explain))
    }

    fn answer(&mut self, said: &Utterance) -> Option<Reply> {
        let question = self.question.take()?;
        let client = self.client.take()?;
        let result = self.settle(&client, question, said.as_str());
        self.client = Some(client);
        result.map(|r| r.unwrap_or_else(explain))
    }

    fn forget(&mut self) {
        self.question = None;
    }
}

impl Action {
    fn apply(self, client: &Client, item: &Item) -> Result<(), Error> {
        match self {
            Action::CheckOff => client.check_off(&item.id),
            Action::Remove => client.remove(&item.id),
        }
    }

    fn done(self, names: &[String]) -> String {
        match self {
            Action::CheckOff => format!("Checked off {}.", join(names, "and")),
            Action::Remove => format!("Removed {}.", join(names, "and")),
        }
    }
}

fn explain(e: Error) -> Reply {
    match e {
        Error::Unreachable(why) => {
            eprintln!("kitchen-voice: shopping list: {why}");
            Reply::say("Sorry, I can't reach the shopping list right now.")
        }
        Error::Refused(why) => {
            eprintln!("kitchen-voice: shopping list refused: {why}");
            Reply::say("Sorry, the shopping list didn't accept that.")
        }
    }
}

fn add(client: &Client, items: &[NewItem]) -> Result<Reply, Error> {
    let mut added = Vec::new();
    let mut updated = Vec::new();
    let mut already = Vec::new();
    for item in items {
        let said = describe(&item.name, &item.quantity);
        match client.add(&item.name, &item.quantity)? {
            Outcome::New | Outcome::Restored => added.push(said),
            Outcome::Exists if !item.quantity.is_empty() => updated.push(said),
            Outcome::Exists => already.push(said),
        }
    }
    let mut said = Vec::new();
    if !added.is_empty() {
        said.push(format!("Added {}.", join(&added, "and")));
    }
    if !updated.is_empty() {
        said.push(format!("Changed it to {}.", join(&updated, "and")));
    }
    if !already.is_empty() {
        said.push(format!(
            "You already have {} on the list.",
            join(&already, "and")
        ));
    }
    Ok(Reply::say(said.join(" ")))
}

fn read(items: &[Item]) -> Reply {
    if items.is_empty() {
        return Reply::say("There's nothing on the shopping list.");
    }
    let mut said: Vec<String> = items
        .iter()
        .take(READ_AT_MOST)
        .map(|i| describe(&i.name, &i.quantity))
        .collect();
    if items.len() > READ_AT_MOST {
        said.push(format!("{} more", items.len() - READ_AT_MOST));
    }
    Reply::say(format!("You need {}.", join(&said, "and")))
}

fn ask(client: &Client, name: &str) -> Result<Reply, Error> {
    let mut found = client.find(name)?;
    found.retain(|i| !i.checked);
    let names: Vec<String> = found
        .iter()
        .map(|i| describe(&i.name, &i.quantity))
        .collect();
    Ok(Reply::say(if names.is_empty() {
        format!("No, {} isn't on the list.", describe(name, ""))
    } else {
        format!("Yes, you have {} on the list.", join(&names, "and"))
    }))
}

fn yes(said: &str) -> bool {
    matches!(
        said.split([',', ' ']).next(),
        Some("yes" | "yeah" | "yep" | "yup" | "sure" | "correct" | "confirm")
    ) || matches!(said, "do it" | "go ahead" | "remove everything")
}

fn no(said: &str) -> bool {
    matches!(
        said.split([',', ' ']).next(),
        Some("no" | "nope" | "nah" | "neither" | "none" | "don't")
    )
}

/// The items an answer to "Which one: whole milk or oat milk?" refers to.
fn pick(items: &[Item], said: &str) -> Vec<Item> {
    if matches!(
        said,
        "both" | "all" | "all of them" | "both of them" | "everything"
    ) {
        return items.to_vec();
    }
    let ordinal = ["first", "second", "third", "fourth"]
        .iter()
        .position(|o| said.split_whitespace().any(|w| w == *o));
    if let Some(item) = ordinal.and_then(|i| items.get(i)) {
        return vec![item.clone()];
    }
    // Match on the words that tell the candidates apart: for "the oat one",
    // "oat" does and "milk" wouldn't.
    let heard: Vec<String> = said.split([' ', ',']).map(singular).collect();
    let words = |i: &Item| -> Vec<String> {
        i.name
            .to_lowercase()
            .split_whitespace()
            .map(singular)
            .collect()
    };
    let telling = |item: &Item| -> usize {
        words(item)
            .iter()
            .filter(|w| heard.contains(w) && !items.iter().all(|i| words(i).contains(w)))
            .count()
    };
    let best = items.iter().map(telling).max().unwrap_or(0);
    if best == 0 {
        // "the plain milk" when the choice is milk or oat milk won't match
        // anything, but naming one exactly does.
        return items
            .iter()
            .filter(|i| same_thing(&i.name, said))
            .cloned()
            .collect();
    }
    items
        .iter()
        .filter(|i| telling(i) == best)
        .cloned()
        .collect()
}

fn same_thing(a: &str, b: &str) -> bool {
    let key =
        |s: &str| -> Vec<String> { s.to_lowercase().split_whitespace().map(singular).collect() };
    key(a) == key(b)
}

/// Good enough to see that "lemon" and "lemons" are the same thing.
fn singular(word: &str) -> String {
    let word = word.trim_matches(',');
    for (plural, single) in [("ies", "y"), ("oes", "o"), ("ches", "ch"), ("shes", "sh")] {
        if let Some(stem) = word.strip_suffix(plural).filter(|s| s.len() > 1) {
            return format!("{stem}{single}");
        }
    }
    match word.strip_suffix('s') {
        Some(stem) if stem.len() > 2 && !stem.ends_with('s') => stem.to_string(),
        _ => word.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(names: &[&str]) -> Vec<Item> {
        names
            .iter()
            .map(|n| Item {
                id: n.to_string(),
                name: n.to_string(),
                quantity: String::new(),
                checked: false,
            })
            .collect()
    }

    #[test]
    fn picking() {
        let milks = items(&["Whole milk", "Oat milk", "Coconut milk"]);
        let picked = |said: &str| -> Vec<String> {
            pick(&milks, said).into_iter().map(|i| i.name).collect()
        };
        assert_eq!(picked("oat milk"), ["Oat milk"]);
        assert_eq!(picked("the oat one"), ["Oat milk"]);
        assert_eq!(picked("the second one"), ["Oat milk"]);
        assert_eq!(picked("oat and coconut"), ["Oat milk", "Coconut milk"]);
        assert_eq!(picked("all of them").len(), 3);
        assert!(picked("milk").is_empty());
        assert!(picked("add eggs").is_empty());
    }

    #[test]
    fn plurals() {
        for (a, b) in [
            ("Lemon", "lemons"),
            ("Berries", "berry"),
            ("tomatoes", "Tomato"),
            ("Peaches", "peach"),
        ] {
            assert!(same_thing(a, b), "{a} {b}");
        }
        assert!(!same_thing("Milk", "Oat milk"));
        assert!(!same_thing("Glass", "Gla"));
    }
}
