//! Kitchen timers: any number of them, named or not.

use super::words::{capitalize, join, number};
use super::{Reply, Skill, Utterance};
use kitchen_config::voice_ipc::{monotonic_ms, Timer};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// An alarm nobody comes to stop gives up eventually.
const RING_FOR: u64 = 5 * 60 * 1000;

const LONGEST: Duration = Duration::from_secs(24 * 60 * 60);

/// The timers, shared by the skill that sets them and the service that
/// rings and shows them.
#[derive(Clone)]
pub struct Timers(Arc<Mutex<Inner>>);

struct Inner {
    timers: Vec<Timer>,
    file: PathBuf,
}

impl Timers {
    /// Timers are kept in `file`. That has to be somewhere a reboot clears,
    /// as it does the clock they're on.
    pub fn load(file: PathBuf) -> Self {
        let timers = std::fs::read_to_string(&file)
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        Timers(Arc::new(Mutex::new(Inner { timers, file })))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// All timers, the next to go off first.
    pub fn list(&self) -> Vec<Timer> {
        self.lock().timers.clone()
    }

    pub fn start(&self, name: String, duration: Duration) {
        let mut inner = self.lock();
        let id = inner.timers.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        inner.timers.push(Timer {
            id,
            name,
            ends_at: monotonic_ms() + duration.as_millis() as u64,
            ringing: false,
        });
        inner.changed();
    }

    /// Cancel a timer, or silence it if it's ringing.
    pub fn stop(&self, id: u32) {
        let mut inner = self.lock();
        inner.timers.retain(|t| t.id != id);
        inner.changed();
    }

    /// Give a timer more time. One that's ringing starts again from now.
    fn extend(&self, id: u32, by: Duration) {
        let mut inner = self.lock();
        for t in inner.timers.iter_mut().filter(|t| t.id == id) {
            t.ends_at = t.ends_at.max(monotonic_ms()) + by.as_millis() as u64;
            t.ringing = false;
        }
        inner.changed();
    }

    pub fn any_ringing(&self) -> bool {
        self.lock().timers.iter().any(|t| t.ringing)
    }

    /// Set off the timers that are done, returning the names of those that
    /// weren't ringing yet.
    pub fn ring_due(&self) -> Vec<String> {
        self.ring_due_at(monotonic_ms())
    }

    fn ring_due_at(&self, now: u64) -> Vec<String> {
        let mut inner = self.lock();
        let before = inner.timers.len();
        inner.timers.retain(|t| now < t.ends_at + RING_FOR);
        let mut names = Vec::new();
        for t in &mut inner.timers {
            if !t.ringing && t.ends_at <= now {
                t.ringing = true;
                names.push(t.name.clone());
            }
        }
        if !names.is_empty() || inner.timers.len() != before {
            inner.changed();
        }
        names
    }
}

impl Inner {
    fn changed(&mut self) {
        self.timers.sort_by_key(|t| t.ends_at);
        let json = serde_json::to_string(&self.timers).expect("timers serialize");
        if let Err(e) = std::fs::write(&self.file, json) {
            // They still work, they just won't survive a restart.
            eprintln!("kitchen-voice: can't save timers: {e}");
        }
    }
}

pub struct TimerSkill {
    timers: Timers,
    question: Option<Question>,
}

/// What we asked and are waiting to hear about.
enum Question {
    HowLong { label: String },
    CancelWhich,
}

impl TimerSkill {
    pub fn new(timers: Timers) -> Self {
        TimerSkill {
            timers,
            question: None,
        }
    }

    fn set(&mut self, label: String, duration: Option<Duration>) -> Reply {
        let Some(duration) = duration else {
            self.question = Some(Question::HowLong { label });
            return Reply::ask("For how long?");
        };
        if duration.is_zero() || duration > LONGEST {
            return Reply::say("Sorry, timers can be up to 24 hours.");
        }
        let (name, reply) = if label.is_empty() {
            let name = format!("{} timer", as_adjective(duration));
            (name, format!("Timer set for {}.", say(duration)))
        } else {
            let name = capitalize(&format!("{label} timer"));
            let reply = format!("{name} set for {}.", say(duration));
            (name, reply)
        };
        self.timers.start(name, duration);
        Reply::say(reply)
    }

    fn cancel(&mut self, which: &Which) -> Reply {
        let all = self.timers.list();
        if all.is_empty() {
            return Reply::say("There's no timer running.");
        }
        let mut found = which.of(&all);
        // "Stop the timer" while one rings means that one.
        if *which == Which::Unsaid && all.iter().any(|t| t.ringing) {
            found.retain(|t| t.ringing);
            for t in &found {
                self.timers.stop(t.id);
            }
            return Reply::say("Okay.");
        }
        match found.as_slice() {
            [] => Reply::say(format!("There's no such timer. {}", self.describe(&all))),
            [_, _, ..] if *which != Which::All => {
                self.question = Some(Question::CancelWhich);
                let names: Vec<String> = found.iter().map(|t| the(&t.name)).collect();
                Reply::ask(format!("Which one: {}?", join(&names, "or")))
            }
            _ => {
                for t in &found {
                    self.timers.stop(t.id);
                }
                match found.as_slice() {
                    [one] => Reply::say(format!("Cancelled {}.", the(&one.name))),
                    more => Reply::say(format!("Cancelled {} timers.", more.len())),
                }
            }
        }
    }

    fn extend(&mut self, which: &Which, by: Duration) -> Reply {
        let all = self.timers.list();
        // Without a name: the one ringing, or else next to.
        let Some(timer) = which.of(&all).first().cloned() else {
            return Reply::say("There's no timer running.");
        };
        self.timers.extend(timer.id, by);
        Reply::say(format!("Added {} to {}.", say(by), the(&timer.name)))
    }

    fn describe(&self, timers: &[Timer]) -> String {
        let now = monotonic_ms();
        let left: Vec<String> = timers
            .iter()
            .map(|t| match t.ends_at.saturating_sub(now) {
                0 => format!("{} is done", the(&t.name)),
                ms => {
                    let left = Duration::from_secs(ms.div_ceil(1000));
                    format!("{} has {} left", the(&t.name), say(left))
                }
            })
            .collect();
        match left.is_empty() {
            true => "There's no timer running.".into(),
            false => format!("{}.", capitalize(&join(&left, "and"))),
        }
    }
}

impl Skill for TimerSkill {
    fn handle(&mut self, said: &Utterance) -> Option<Reply> {
        let all = self.timers.list();
        let command = parse(said.as_str(), !all.is_empty(), self.timers.any_ringing())?;
        Some(match command {
            Command::Set { label, duration } => self.set(label, duration),
            Command::Cancel(which) => self.cancel(&which),
            Command::Extend(which, by) => self.extend(&which, by),
            Command::Ask => Reply::say(self.describe(&all)),
        })
    }

    fn answer(&mut self, said: &Utterance) -> Option<Reply> {
        let said = words(said.as_str());
        match self.question.take()? {
            Question::HowLong { label } => {
                let (duration, _, _) = find_duration(&said)?;
                Some(self.set(label, Some(duration)))
            }
            Question::CancelWhich => match Which::parse(&said) {
                Which::Unsaid => None,
                which if which.of(&self.timers.list()).is_empty() => None,
                which => Some(self.cancel(&which)),
            },
        }
    }

    fn forget(&mut self) {
        self.question = None;
    }
}

/// "Pasta timer" in the middle of a sentence.
fn the(name: &str) -> String {
    format!("the {}", name.to_lowercase())
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Set {
        label: String,
        duration: Option<Duration>,
    },
    Cancel(Which),
    Extend(Which, Duration),
    Ask,
}

/// The timer someone means.
#[derive(Debug, PartialEq, Eq)]
enum Which {
    Unsaid,
    All,
    /// Words of its name: "pasta", or "10 minute".
    Named(String),
}

impl Which {
    fn parse(words: &[&str]) -> Self {
        if words.iter().any(|w| {
            matches!(
                *w,
                "all" | "both" | "every" | "everything" | "timers" | "alarms"
            )
        }) {
            return Which::All;
        }
        let name = match find_duration(words) {
            Some((duration, _, _)) => as_adjective(duration),
            None => label(words),
        };
        match name.is_empty() {
            true => Which::Unsaid,
            false => Which::Named(name),
        }
    }

    fn of(&self, timers: &[Timer]) -> Vec<Timer> {
        let matches = |t: &&Timer| match self {
            Which::Named(name) => {
                let of_timer = t.name.to_lowercase();
                let of_timer: Vec<&str> = of_timer.split(' ').collect();
                name.split(' ').all(|w| of_timer.contains(&w))
            }
            _ => true,
        };
        timers.iter().filter(matches).cloned().collect()
    }
}

/// "ten-minute" is as good as "ten minute", and commas mean nothing here.
fn words(said: &str) -> Vec<&str> {
    said.split([' ', '-', ','])
        .filter(|w| !w.is_empty())
        .collect()
}

/// `running` and `ringing`: whether any timer is. That decides whether a
/// bare "stop" or "how long" has anything to do with timers.
fn parse(said: &str, running: bool, ringing: bool) -> Option<Command> {
    let words = words(said);
    let first = *words.first()?;
    let duration = find_duration(&words);
    let mentions = |names: &[&str]| words.iter().any(|w| names.contains(w));
    let timer = mentions(&["timer", "timers"]);

    let stopping = match words.as_slice() {
        ["turn" | "shut", rest @ ..] => rest.contains(&"off"),
        _ => matches!(
            first,
            "cancel" | "stop" | "delete" | "remove" | "clear" | "end" | "silence" | "dismiss"
        ),
    };
    if stopping && (timer || mentions(&["alarm", "alarms"])) {
        return Some(Command::Cancel(Which::parse(&words)));
    }
    if ringing
        && matches!(
            words.join(" ").as_str(),
            "stop"
                | "cancel"
                | "silence"
                | "quiet"
                | "be quiet"
                | "dismiss"
                | "turn it off"
                | "turn that off"
                | "stop it"
                | "enough"
                | "off"
        )
    {
        return Some(Command::Cancel(Which::Unsaid));
    }

    let asking = matches!(
        first,
        "how"
            | "how's"
            | "what"
            | "what's"
            | "when"
            | "is"
            | "are"
            | "do"
            | "check"
            | "show"
            | "list"
    );
    let about_time = said.starts_with("how much time") || said.starts_with("how much longer");
    if asking && (timer || about_time || running && said.starts_with("how long")) {
        return Some(Command::Ask);
    }

    if let (true, Some((by, start, end))) = (timer, duration) {
        // "add five minutes to the timer", but not "add a five minute timer"
        let rest = &words[end..];
        if matches!(first, "add" | "give" | "put") && matches!(rest.first(), Some(&("to" | "on"))) {
            return Some(Command::Extend(Which::parse(rest), by));
        }
        if first == "extend" {
            return Some(Command::Extend(
                Which::parse(&[&words[..start], rest].concat()),
                by,
            ));
        }
    }

    // "Timer" is sometimes heard as "time": fine if there's a duration.
    let setting = matches!(
        first,
        "set" | "said" | "start" | "make" | "create" | "begin"
    );
    if timer || setting && duration.is_some() && mentions(&["time"]) {
        let (before, after) = match duration {
            Some((_, start, end)) => (&words[..start], &words[end..]),
            None => (&words[..], &[][..]),
        };
        return Some(Command::Set {
            label: label(&[before, after].concat()),
            duration: duration.map(|(d, _, _)| d),
        });
    }
    None
}

/// What's left of a command once the words every timer command has are gone.
fn label(words: &[&str]) -> String {
    let mut left: Vec<&str> = words
        .iter()
        .copied()
        .filter(|w| {
            !matches!(
                *w,
                "set"
                    | "said" // "set", misheard
                    | "sat"
                    | "then"
                    | "start"
                    | "make"
                    | "create"
                    | "begin"
                    | "give"
                    | "put"
                    | "add"
                    | "me"
                    | "us"
                    | "a"
                    | "an"
                    | "the"
                    | "that"
                    | "this"
                    | "my"
                    | "our"
                    | "for"
                    | "of"
                    | "on"
                    | "off"
                    | "to"
                    | "in"
                    | "with"
                    | "up"
                    | "another"
                    | "new"
                    | "second"
                    | "third"
                    | "more"
                    | "one"
                    | "it"
                    | "i"
                    | "want"
                    | "need"
                    | "timer"
                    | "timers"
                    | "time" // "time her": "timer", misheard
                    | "her"
                    | "alarm"
                    | "called"
                    | "named"
                    | "cancel"
                    | "stop"
                    | "delete"
                    | "remove"
                    | "clear"
                    | "end"
                    | "silence"
                    | "dismiss"
                    | "turn"
                    | "shut"
                    | "extend"
                    | "by"
            )
        })
        .collect();
    while left.first() == Some(&"and") {
        left.remove(0);
    }
    while left.last() == Some(&"and") {
        left.pop();
    }
    left.join(" ")
}

/// The first duration in `words`, and which words it spans.
fn find_duration(words: &[&str]) -> Option<(Duration, usize, usize)> {
    (0..words.len()).find_map(|start| {
        let (mut seconds, mut used) = time_span(&words[start..])?;
        // "one hour and thirty minutes", or "in thirty minutes" to the ear
        loop {
            let rest = &words[start + used..];
            let and = usize::from(matches!(rest.first(), Some(&("and" | "in"))));
            match time_span(&rest[and.min(rest.len())..]) {
                Some((more, n)) => {
                    seconds += more;
                    used += and + n;
                }
                None => break,
            }
        }
        // Fractions of a second are of no use to a cook, and this also
        // keeps a silly number from overflowing.
        let seconds = seconds.round().clamp(0.0, 1e9);
        Some((Duration::from_secs(seconds as u64), start, start + used))
    })
}

/// "ten minutes", "an hour and a half", "two and a half hours", in seconds,
/// and how many words that took.
fn time_span(words: &[&str]) -> Option<(f64, usize)> {
    const AND_A_HALF: [&str; 3] = ["and", "a", "half"];
    if let ["quarter", "of", "an", "hour", ..] = words {
        return Some((900.0, 4));
    }
    if let ["a", "quarter", "of", "an", "hour", ..] = words {
        return Some((900.0, 5));
    }
    let (amount, mut used) = number(words)?;
    let mut amount = match amount.split_once('/') {
        Some((a, b)) => a.parse::<f64>().ok()? / b.parse::<f64>().ok().filter(|b| *b > 0.0)?,
        None => amount.parse().ok()?,
    };
    // "half an hour", "a couple of minutes"
    if amount == 0.5 && matches!(words.get(used), Some(&("a" | "an"))) {
        used += 1;
    }
    if words[used..].starts_with(&AND_A_HALF) {
        amount += 0.5;
        used += AND_A_HALF.len();
    } else if words.get(used) == Some(&"1/2") {
        amount += 0.5;
        used += 1;
    }
    // "five more minutes"
    if words.get(used) == Some(&"more") {
        used += 1;
    }
    let unit = match *words.get(used)? {
        "second" | "seconds" | "sec" | "secs" => 1.0,
        "minute" | "minutes" | "min" | "mins" => 60.0,
        "hour" | "hours" | "hr" | "hrs" => 3600.0,
        _ => return None,
    };
    used += 1;
    if words[used..].starts_with(&AND_A_HALF) {
        amount += 0.5;
        used += AND_A_HALF.len();
    }
    Some((amount * unit, used))
}

fn parts(duration: Duration) -> Vec<(u64, &'static str)> {
    let s = duration.as_secs();
    // Hours away, nobody cares about the seconds.
    let seconds = if s >= 3600 { 0 } else { s % 60 };
    [
        (s / 3600, "hour"),
        (s / 60 % 60, "minute"),
        (seconds, "second"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .collect()
}

/// "1 hour and 30 minutes"
fn say(duration: Duration) -> String {
    let parts: Vec<String> = parts(duration)
        .into_iter()
        .map(|(n, unit)| format!("{n} {unit}{}", if n == 1 { "" } else { "s" }))
        .collect();
    join(&parts, "and")
}

/// "1 hour 30 minute", as in "1 hour 30 minute timer"
fn as_adjective(duration: Duration) -> String {
    let parts: Vec<String> = parts(duration)
        .into_iter()
        .map(|(n, unit)| format!("{n} {unit}"))
        .collect();
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minutes(m: f64) -> Duration {
        Duration::from_secs_f64(m * 60.0)
    }

    fn set(label: &str, m: f64) -> Option<Command> {
        Some(Command::Set {
            label: label.into(),
            duration: Some(minutes(m)),
        })
    }

    #[test]
    fn setting() {
        for (said, label, m) in [
            ("set a timer for ten minutes", "", 10.0),
            ("set a timer for 10 minutes", "", 10.0),
            ("set a 10-minute timer", "", 10.0),
            ("start a ten minute timer", "", 10.0),
            ("timer for ten minutes", "", 10.0),
            ("ten minute timer", "", 10.0),
            ("set a time for ten minutes", "", 10.0),
            ("add a ten minute timer", "", 10.0),
            ("set another timer for 45 seconds", "", 0.75),
            ("set a timer for twenty five minutes", "", 25.0),
            ("set a timer for an hour", "", 60.0),
            ("set a timer for half an hour", "", 30.0),
            ("set a timer for an hour and a half", "", 90.0),
            ("set a timer for one and a half hours", "", 90.0),
            ("set a timer for 1 1/2 hours", "", 90.0),
            ("set a timer for 1 hour and 30 minutes", "", 90.0),
            ("set a timer for 1 hour, 30 minutes", "", 90.0),
            ("set a timer for two and a half minutes", "", 2.5),
            ("set a timer for a quarter of an hour", "", 15.0),
            ("said a timer for ten minutes", "", 10.0),
            ("then a timer for ten minutes", "", 10.0),
            ("set a timer for an hour in fifteen minutes", "", 75.0),
            ("set a pasta timer for ten minutes", "pasta", 10.0),
            ("set a ten minute pasta timer", "pasta", 10.0),
            ("set a ten minute timer for the pasta", "pasta", 10.0),
            ("set a timer for ten minutes for the pasta", "pasta", 10.0),
            ("set a timer for the pasta for ten minutes", "pasta", 10.0),
            (
                "set a timer called rice and beans for 1 hour",
                "rice and beans",
                60.0,
            ),
        ] {
            assert_eq!(parse(said, false, false), set(label, m), "{said:?}");
        }
        assert_eq!(
            parse("set a pasta timer", false, false),
            Some(Command::Set {
                label: "pasta".into(),
                duration: None
            })
        );
    }

    #[test]
    fn everything_else() {
        let named = |n: &str| Which::Named(n.into());
        for (said, want) in [
            ("cancel the timer", Command::Cancel(Which::Unsaid)),
            ("turn off the alarm", Command::Cancel(Which::Unsaid)),
            ("cancel the pasta timer", Command::Cancel(named("pasta"))),
            (
                "cancel the ten minute timer",
                Command::Cancel(named("10 minute")),
            ),
            ("cancel all timers", Command::Cancel(Which::All)),
            (
                "add five minutes to the timer",
                Command::Extend(Which::Unsaid, minutes(5.0)),
            ),
            (
                "add 5 more minutes to the pasta timer",
                Command::Extend(named("pasta"), minutes(5.0)),
            ),
            (
                "extend the pasta timer by a minute",
                Command::Extend(named("pasta"), minutes(1.0)),
            ),
            ("how much time is left on the timer", Command::Ask),
            ("what timers are running", Command::Ask),
            ("check the timer", Command::Ask),
        ] {
            assert_eq!(parse(said, false, false), Some(want), "{said:?}");
        }
    }

    #[test]
    fn context_decides() {
        assert_eq!(parse("stop", true, false), None);
        let stop = Some(Command::Cancel(Which::Unsaid));
        assert_eq!(parse("stop", true, true), stop);
        assert_eq!(parse("how long", false, false), None);
        assert_eq!(parse("how long", true, false), Some(Command::Ask));
        assert_eq!(
            parse("how much time is left", false, false),
            Some(Command::Ask)
        );
        for said in [
            "add milk to the shopping list",
            "add 5 lemons",
            "what's on the list",
        ] {
            assert_eq!(parse(said, true, true), None, "{said:?}");
        }
    }

    struct Kitchen {
        timers: Timers,
        skills: super::super::Skills,
        file: PathBuf,
    }

    impl Kitchen {
        fn new(name: &str) -> Self {
            let file = std::env::temp_dir().join(format!("{name}-{}.json", std::process::id()));
            let _ = std::fs::remove_file(&file);
            let timers = Timers::load(file.clone());
            let skill = TimerSkill::new(timers.clone());
            Kitchen {
                timers,
                skills: super::super::Skills::new(vec![Box::new(skill)]),
                file,
            }
        }

        #[track_caller]
        fn check(&mut self, said: &str, reply: &str) {
            let said = Utterance::new(said, None);
            assert_eq!(self.skills.respond(&said).text, reply);
        }

        fn names(&self) -> Vec<String> {
            self.timers.list().into_iter().map(|t| t.name).collect()
        }
    }

    impl Drop for Kitchen {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.file);
        }
    }

    #[test]
    fn cooking_dinner() {
        let mut k = Kitchen::new("dinner");
        k.check("Cancel the timer.", "There's no timer running.");
        k.check(
            "Set a timer for ten minutes for the pasta.",
            "Pasta timer set for 10 minutes.",
        );
        k.check("Set a timer.", "For how long?");
        k.check(
            "An hour and a half.",
            "Timer set for 1 hour and 30 minutes.",
        );
        assert_eq!(k.names(), ["Pasta timer", "1 hour 30 minute timer"]);
        k.check(
            "How much time is left?",
            "The pasta timer has 10 minutes left and the 1 hour 30 minute timer has 1 hour and 30 minutes left.",
        );
        k.check(
            "Cancel the timer.",
            "Which one: the pasta timer or the 1 hour 30 minute timer?",
        );
        k.check("The pasta one.", "Cancelled the pasta timer.");
        k.check("Cancel the timer.", "Cancelled the 1 hour 30 minute timer.");
        k.check(
            "Set a timer for 30 hours.",
            "Sorry, timers can be up to 24 hours.",
        );
        assert!(k.names().is_empty());
    }

    #[test]
    fn ringing() {
        let mut k = Kitchen::new("ringing");
        k.check(
            "Set a pasta timer for 1 minute.",
            "Pasta timer set for 1 minute.",
        );
        k.check("Set a rice timer for 1 hour.", "Rice timer set for 1 hour.");
        let now = monotonic_ms();
        assert!(k.timers.ring_due_at(now).is_empty());
        assert_eq!(k.timers.ring_due_at(now + 61_000), ["Pasta timer"]);
        // Announced once, but rings until stopped.
        assert!(k.timers.ring_due_at(now + 62_000).is_empty());
        assert!(k.timers.any_ringing());
        k.check("Stop.", "Okay.");
        assert_eq!(k.names(), ["Rice timer"]);

        assert_eq!(k.timers.ring_due_at(now + 3_601_000), ["Rice timer"]);
        k.check(
            "Add five minutes to the timer.",
            "Added 5 minutes to the rice timer.",
        );
        assert!(!k.timers.any_ringing());

        k.timers.ring_due_at(now + 24 * 3_600_000);
        assert!(k.names().is_empty(), "gives up in the end");
    }

    #[test]
    fn survives_a_restart() {
        let mut k = Kitchen::new("restart");
        k.check(
            "Set a pasta timer for 1 minute.",
            "Pasta timer set for 1 minute.",
        );
        assert_eq!(Timers::load(k.file.clone()).list(), k.timers.list());
    }
}
