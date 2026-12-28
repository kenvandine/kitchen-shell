//! Shopping commands, from what was said to what's on the list and what
//! gets said back.

mod common;

use common::FakeList;
use kitchen_voice::skills::shopping::Shopping;
use kitchen_voice::skills::{Reply, Skills, Utterance};

struct Kitchen {
    list: FakeList,
    skills: Skills,
}

impl Kitchen {
    fn new() -> Self {
        let list = FakeList::start();
        let skills = Skills::new(vec![Box::new(Shopping::new(Some(&list.url), false))]);
        Kitchen { list, skills }
    }

    fn say(&mut self, said: &str) -> Reply {
        self.skills.respond(&Utterance::new(said, "hey kitchen"))
    }

    #[track_caller]
    fn check(&mut self, said: &str, reply: &str, list: &str) {
        assert_eq!(self.say(said).text, reply);
        assert_eq!(self.list.contents(), list);
    }
}

#[test]
fn a_shopping_trip() {
    let mut k = Kitchen::new();
    k.check(
        "What's on the shopping list?",
        "There's nothing on the shopping list.",
        "",
    );
    k.check(
        "Add two cartons of milk, eggs, and bread to the shopping list.",
        "Added 2 cartons of milk, eggs and bread.",
        "Milk (2 cartons), Eggs, Bread",
    );
    k.check(
        "Add milk.",
        "You already have milk on the list.",
        "Milk (2 cartons), Eggs, Bread",
    );
    k.check(
        "We need a dozen eggs.",
        "Changed it to 1 dozen eggs.",
        "Milk (2 cartons), Eggs (1 dozen), Bread",
    );
    k.check(
        "What's on the list?",
        "You need 2 cartons of milk, 1 dozen eggs and bread.",
        "Milk (2 cartons), Eggs (1 dozen), Bread",
    );
    k.check(
        "Is bread on the list?",
        "Yes, you have bread on the list.",
        "Milk (2 cartons), Eggs (1 dozen), Bread",
    );
    k.check(
        "Check off the bread and butter.",
        "Checked off bread. I didn't find butter on the list.",
        "Milk (2 cartons), Eggs (1 dozen), [x] Bread",
    );
    k.check(
        "Do we need bread?",
        "No, bread isn't on the list.",
        "Milk (2 cartons), Eggs (1 dozen), [x] Bread",
    );
    k.check(
        "Remove eggs from the list.",
        "Removed eggs.",
        "Milk (2 cartons), [x] Bread",
    );
    k.check(
        "Clear the bought items.",
        "Cleared 1 bought item.",
        "Milk (2 cartons)",
    );
}

#[test]
fn asks_when_a_name_is_unclear() {
    let mut k = Kitchen::new();
    k.say("Add whole milk, oat milk and eggs.");
    let reply = k.say("Remove milk and eggs.");
    assert_eq!(
        reply.text,
        "Removed eggs. Which one: whole milk or oat milk?"
    );
    assert!(reply.expects_answer);
    k.check("The oat one.", "Removed oat milk.", "Whole milk");

    // Naming one exactly doesn't need a question.
    k.say("Add milk.");
    k.check(
        "Check off milk.",
        "Checked off milk.",
        "Whole milk, [x] Milk",
    );
}

#[test]
fn an_unanswered_question_does_nothing() {
    let mut k = Kitchen::new();
    k.say("Add whole milk and oat milk.");
    k.say("Remove milk.");
    k.check("Neither.", "Okay.", "Whole milk, Oat milk");
    k.say("Remove milk.");
    k.check("Never mind.", "Okay.", "Whole milk, Oat milk");
    k.say("Remove milk.");
    k.check("Add eggs.", "Added eggs.", "Whole milk, Oat milk, Eggs");
}

#[test]
fn emptying_the_list_needs_a_yes() {
    let mut k = Kitchen::new();
    k.say("Add eggs.");
    let question = "Remove everything from the shopping list?";
    k.check("Clear the shopping list.", question, "Eggs");
    k.check("No.", "Okay, I left it alone.", "Eggs");
    k.check("Clear the shopping list.", question, "Eggs");
    k.skills.forget();
    k.check("Yes.", "Sorry, I can't help with \"yes\".", "Eggs");
    k.check("Clear the shopping list.", question, "Eggs");
    k.check("Yes, please.", "The list is empty.", "");
}

#[test]
fn says_when_the_list_is_out_of_reach() {
    let say = |url: Option<&str>| {
        Skills::new(vec![Box::new(Shopping::new(url, false))])
            .respond(&Utterance::new("Add milk.", "hey kitchen"))
            .text
    };
    assert_eq!(say(None), "The shopping list isn't set up yet.");
    // Port 9 (discard) has nothing listening on it.
    assert_eq!(
        say(Some("http://127.0.0.1:9")),
        "Sorry, I can't reach the shopping list right now."
    );
}
