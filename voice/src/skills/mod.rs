//! What voice commands can do.
//!
//! Each [`Skill`] looks at an utterance and either acts on it or passes. To
//! add one (say, unit conversions), implement the trait and list it in
//! `main.rs`; nothing in the audio pipeline needs to change.

pub mod shopping;
pub mod timers;
mod words;

/// A transcribed command, tidied up for matching: lower case, without the
/// wake word, polite filler or closing punctuation. Commas are kept, since
/// they separate items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utterance(String);

/// What to tell the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    /// The reply is a question: listen for the answer straight away, and
    /// give it to the same skill's [`Skill::answer`].
    pub expects_answer: bool,
}

pub trait Skill {
    /// Act on a command, or return `None` if it isn't one of this skill's.
    fn handle(&mut self, said: &Utterance) -> Option<Reply>;

    /// The answer to this skill's own question. `None` if it isn't one, in
    /// which case it's treated as a new command.
    fn answer(&mut self, _said: &Utterance) -> Option<Reply> {
        None
    }

    /// The question won't be answered; forget it.
    fn forget(&mut self) {}
}

impl Reply {
    pub fn say(text: impl Into<String>) -> Self {
        Reply {
            text: text.into(),
            expects_answer: false,
        }
    }

    pub fn ask(text: impl Into<String>) -> Self {
        Reply {
            text: text.into(),
            expects_answer: true,
        }
    }
}

impl Utterance {
    /// `wake_word`: what the transcript opens with, if the recording did.
    pub fn new(transcript: &str, wake_word: Option<&str>) -> Self {
        let mut text = String::with_capacity(transcript.len());
        let chars: Vec<char> = transcript.to_lowercase().chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            let in_number = i > 0
                && chars[i - 1].is_ascii_digit()
                && chars.get(i + 1).is_some_and(char::is_ascii_digit);
            match c {
                '\u{2019}' => text.push('\''),
                '.' if in_number => text.push('.'),
                ',' if in_number => {}
                ',' | ';' => text.push_str(", "),
                '\'' | '%' | '/' | '&' => text.push(c),
                c if c.is_alphanumeric() => text.push(c),
                '-' if !text.is_empty() => text.push('-'),
                _ => text.push(' '),
            }
        }
        let mut words: Vec<&str> = text
            .split_whitespace()
            .filter(|w| !matches!(*w, "um" | "uh" | "umm" | "uhh" | "-"))
            .collect();

        if let Some(wake_word) = wake_word {
            strip_wake_word(&mut words, wake_word);
        }
        // Repeat, since people stack these: "okay, could you please ...".
        loop {
            let rest = [
                &["please"][..],
                &["okay"],
                &["ok"],
                &["hey"],
                &["and"],
                &["can", "you"],
                &["could", "you"],
                &["would", "you"],
            ]
            .iter()
            .find_map(|p| strip_words(&words, p).map(<[&str]>::to_vec));
            match rest {
                Some(rest) => words = rest,
                None => break,
            }
        }
        while let Some(last) = words.pop() {
            match last.trim_end_matches(',') {
                "" | "please" | "thanks" => {}
                "you" if words.last() == Some(&"thank") => {
                    words.pop();
                }
                last => {
                    words.push(last);
                    break;
                }
            }
        }
        Utterance(words.join(" "))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The words after `prefix`, ignoring commas in between.
fn strip_words<'a, 'b>(words: &'b [&'a str], prefix: &[&str]) -> Option<&'b [&'a str]> {
    let matches = words.len() >= prefix.len()
        && words
            .iter()
            .zip(prefix)
            .all(|(w, p)| w.trim_end_matches(',') == *p);
    matches.then(|| &words[prefix.len()..])
}

/// Remove everything up to the end of the wake word. Its last word is what
/// gives it away: the first ones are short, and often heard as something
/// else ("pay kitchen", "a kitchen"). Even that isn't always spelled our
/// way, so close is good enough.
fn strip_wake_word(words: &mut Vec<&str>, wake_word: &str) {
    let wake: Vec<&str> = wake_word.split_whitespace().collect();
    let Some(last) = wake.last() else { return };
    let allowed = if last.len() < 5 { 1 } else { 2 };
    // There can be a word or two in front from before the recording.
    let end = words
        .iter()
        .take(wake.len() + 3)
        .position(|w| edit_distance(w.trim_end_matches(','), last) <= allowed);
    if let Some(end) = end {
        words.drain(..=end);
    }
}

/// Whether `word` could be what the end of the wake word was heard as.
pub(crate) fn is_tail_of(word: &str, wake_word: &str) -> bool {
    let word = word.trim_end_matches(',').to_lowercase();
    let start = wake_word.len().saturating_sub(word.len());
    let tail = wake_word.get(start..).unwrap_or(wake_word);
    word.len() >= 2 && edit_distance(&word, tail) <= 1
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let substitute = diagonal + usize::from(ca != *cb);
            diagonal = row[j + 1];
            row[j + 1] = substitute.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[b.len()]
}

/// Offers each utterance to the skills in turn, and keeps track of which
/// one is waiting for an answer.
pub struct Skills {
    skills: Vec<Box<dyn Skill>>,
    asking: Option<usize>,
}

impl Skills {
    pub fn new(skills: Vec<Box<dyn Skill>>) -> Self {
        Skills {
            skills,
            asking: None,
        }
    }

    pub fn respond(&mut self, said: &Utterance) -> Reply {
        let never_mind = matches!(
            said.as_str(),
            "cancel" | "never mind" | "nevermind" | "stop" | "forget it"
        );
        if let Some(i) = self.asking.take() {
            if never_mind {
                self.skills[i].forget();
                return Reply::say("Okay.");
            }
            if let Some(reply) = self.skills[i].answer(said) {
                return self.track(i, reply);
            }
            self.skills[i].forget();
        }
        for i in 0..self.skills.len() {
            if let Some(reply) = self.skills[i].handle(said) {
                return self.track(i, reply);
            }
        }
        // Last, since "stop" can mean a ringing timer.
        if never_mind {
            return Reply::say("Okay.");
        }
        Reply::say(format!("Sorry, I can't help with \"{}\".", said.as_str()))
    }

    /// Nobody answered.
    pub fn forget(&mut self) {
        if let Some(i) = self.asking.take() {
            self.skills[i].forget();
        }
    }

    fn track(&mut self, skill: usize, reply: Reply) -> Reply {
        if reply.expects_answer {
            self.asking = Some(skill);
        }
        reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tidy(s: &str) -> String {
        Utterance::new(s, Some("hey kitchen")).as_str().to_string()
    }

    #[test]
    fn tidies_transcripts() {
        for (said, want) in [
            (
                "Add eggs, milk, and bread to the shopping list.",
                "add eggs, milk, and bread to the shopping list",
            ),
            ("Hey, Kitchen! Add eggs.", "add eggs"),
            ("Kitchen, what\u{2019}s on the list?", "what's on the list"),
            ("Okay, could you please add eggs, please?", "add eggs"),
            (
                "Add 1.5 pounds of beef. Thank you.",
                "add 1.5 pounds of beef",
            ),
            ("Add 2% milk", "add 2% milk"),
            ("Add all-purpose flour", "add all-purpose flour"),
            ("Hey Kitchen.", ""),
            ("Hey Kitchin, add milk.", "add milk"),
            ("Pay kitchen at 3 lemons", "at 3 lemons"),
            ("...so yeah. Hey kitchen, add milk.", "add milk"),
            ("Hey kitchen, add kitchen towels.", "add kitchen towels"),
            ("Add chicken to the list.", "add chicken to the list"),
            ("...", ""),
        ] {
            assert_eq!(tidy(said), want, "{said:?}");
        }
        // No wake word to remove after a tap on the microphone button.
        let tapped = Utterance::new("Kitchen towels.", None);
        assert_eq!(tapped.as_str(), "kitchen towels");
    }

    #[test]
    fn leftovers_of_the_wake_word() {
        for word in ["her", "Her", "ter", "meter"] {
            assert!(is_tail_of(word, "demeter"), "{word:?}");
        }
        for word in ["add", "set", "get", "we", "how", "what's", "a", "cancel"] {
            assert!(!is_tail_of(word, "demeter"), "{word:?}");
        }
    }

    /// Asks a question about "ask", and takes "yes" for an answer.
    struct Fake(bool);
    impl Skill for Fake {
        fn handle(&mut self, said: &Utterance) -> Option<Reply> {
            (said.as_str() == "ask").then(|| {
                self.0 = true;
                Reply::ask("Really?")
            })
        }
        fn answer(&mut self, said: &Utterance) -> Option<Reply> {
            assert!(self.0);
            (said.as_str() == "yes").then(|| Reply::say("Done."))
        }
        fn forget(&mut self) {
            self.0 = false;
        }
    }

    #[test]
    fn answers_go_to_the_skill_that_asked() {
        let say = |s: &mut Skills, t: &str| s.respond(&Utterance::new(t, None)).text;
        let mut s = Skills::new(vec![Box::new(Fake(false))]);
        assert_eq!(say(&mut s, "Yes."), "Sorry, I can't help with \"yes\".");
        assert_eq!(say(&mut s, "Ask."), "Really?");
        assert_eq!(say(&mut s, "Yes."), "Done.");
        assert_eq!(say(&mut s, "Ask."), "Really?");
        assert_eq!(say(&mut s, "Ask."), "Really?");
        assert_eq!(say(&mut s, "Never mind."), "Okay.");
        assert_eq!(say(&mut s, "Yes."), "Sorry, I can't help with \"yes\".");
    }
}
