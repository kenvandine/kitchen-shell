//! Recognizing the wake word in what speech-to-text makes of it, which is
//! rarely how it's spelled: "Athena" comes out as "Acena", "A Zena" or
//! "Hey, Pathina".

/// Words (of the `heard` ones) up to and including the wake word, if that's
/// what they start with. Only a "hey", or something like it, can come first.
pub fn wake_word(heard: &[&str], phrase: &str) -> Option<usize> {
    let phrase: Vec<&str> = phrase.split_whitespace().collect();
    // A name is enough by itself, but "kitchen" isn't if it's "hey kitchen".
    let (hey, name) = match phrase.as_slice() {
        ["hey", name @ ..] if !name.is_empty() => (true, name),
        name => (false, name),
    };
    let wanted = sounds(&name.concat());
    // One more than it has: "a Zena".
    let most = name.len() + 1;

    let first = heard.first()?;
    let ends = |from: usize| (from + 1..=heard.len().min(from + most)).rev();
    if !hey {
        // "Hey" can also have run into it: "Heathena".
        for end in ends(0) {
            let sound = sounds(&heard[..end].concat());
            for skip in 0..=3.min(sound.len()) {
                if close(&sound[skip..], &wanted) {
                    return Some(end);
                }
            }
        }
    }
    let first: String = letters(first).collect();
    let like_hey = match hey {
        true => matches!(first.as_str(), "hey" | "hay" | "pay" | "ay" | "eh"),
        false => first.len() <= 4,
    };
    if like_hey {
        return ends(1).find(|end| close(&sounds(&heard[1..*end].concat()), &wanted));
    }
    None
}

fn letters(word: &str) -> impl Iterator<Item = char> + '_ {
    word.chars()
        .filter(|c| c.is_alphabetic())
        .flat_map(char::to_lowercase)
}

/// The letters of `text`, with those that get confused made the same: S
/// stands for every hissing sound. Doubled letters count once.
fn sounds(text: &str) -> Vec<char> {
    let letters: Vec<char> = letters(text).collect();
    let mut sounds = Vec::new();
    let mut i = 0;
    while i < letters.len() {
        let next = letters.get(i + 1);
        let (sound, used) = match (letters[i], next) {
            ('t' | 'p' | 's', Some('h')) => ('S', 2),
            ('c', Some('e' | 'i' | 'y')) => ('S', 1),
            ('c', Some('k')) => ('k', 2),
            ('c' | 'q', _) => ('k', 1),
            ('f' | 'v' | 's' | 'z', _) => ('S', 1),
            ('y', _) => ('i', 1),
            (c, _) => (c, 1),
        };
        if sounds.last() != Some(&sound) {
            sounds.push(sound);
        }
        i += used;
    }
    sounds
}

/// Whether they differ by one vowel at most.
fn close(a: &[char], b: &[char]) -> bool {
    let vowel = |c: char| "aeiou".contains(c);
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a == b || vowel(*a) && vowel(*b))
        && a.iter().zip(b).filter(|(a, b)| a != b).count() <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(text: &str, phrase: &str) -> Option<usize> {
        let words: Vec<&str> = text.split_whitespace().collect();
        wake_word(&words, phrase)
    }

    /// All of these are what the model really made of it.
    #[test]
    fn wakes() {
        for (text, words) in [
            ("Athena.", 1),
            ("Athena add milk to the list.", 1),
            ("Hey, Athena, add milk", 2),
            ("Hey Acena.", 2),
            ("Pay Athena.", 2),
            ("Pathina.", 1),
            ("Hasina?", 1),
            ("Heathena add milk", 1),
            ("A Zena.", 2),
            ("Hey Yazena,", 2),
            ("Hey Avena.", 2),
        ] {
            assert_eq!(heard(text, "athena"), Some(words), "{text:?}");
        }
        for text in [
            "Hey, Demeter.",
            "Hey, De Meeter.",
            "Demeter had milk",
            "Dimeter",
        ] {
            assert!(heard(text, "demeter").is_some(), "{text:?}");
        }
        assert_eq!(heard("Hey, Kitchin, add milk", "hey kitchen"), Some(2));
    }

    #[test]
    fn stays_asleep() {
        for text in [
            "",
            "Hey.",
            "Hey, a theme party would be fun",
            "He has seen a movie",
            "I've seen a mouse",
            "I've seen her.",
            "I think now",
            "The antenna on the roof",
            "Tina and Nathan are coming over.",
            "At the end of the day, I think",
            "Hey, Apollo, come here.",
            "Is there anything in the fridge?",
            "I was going to call Athena",
            "Hey, Ethan and Anna",
            "Hey, the arena show starts",
        ] {
            assert_eq!(heard(text, "athena"), None, "{text:?}");
        }
        for text in [
            "The meter on the thermometer",
            "Did you meet her",
            "Hey, the meter maid",
        ] {
            assert_eq!(heard(text, "demeter"), None, "{text:?}");
        }
        assert_eq!(heard("The kitchen is a mess", "hey kitchen"), None);
    }
}
