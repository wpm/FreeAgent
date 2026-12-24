//! Comparing what people say with the secret object's name, word by word.

/// The words of `text` as names are compared: lower case, without
/// punctuation or the articles *a*, *an* and *the*, each made singular.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| !w.is_empty() && !matches!(w.as_str(), "a" | "an" | "the"))
        .map(|w| singular(&w))
        .collect()
}

/// A crude singular: enough to make "teapots" a "teapot" and "boxes" a
/// "box", for both sides of a comparison alike.
fn singular(word: &str) -> String {
    let n = word.len();
    if n > 4 && word.ends_with("ies") {
        format!("{}y", &word[..n - 3])
    } else if n > 4
        && word.ends_with("es")
        && ["s", "x", "z", "ch", "sh"]
            .iter()
            .any(|end| word[..n - 2].ends_with(end))
    {
        word[..n - 2].to_owned()
    } else if n > 3 && word.ends_with('s') && !word.ends_with("ss") && !word.ends_with("us") {
        word[..n - 1].to_owned()
    } else {
        word.to_owned()
    }
}

/// The words of the secret's name that matter: without a leading "pair
/// of", so "a pair of scissors" is named by "scissors".
fn name(secret: &str) -> Vec<String> {
    let mut name = words(secret);
    if name.len() > 2 && name[0] == "pair" && name[1] == "of" {
        name.drain(..2);
    }
    name
}

/// Whether `text` names `secret`: its words hold the name's words, in
/// order, side by side.
pub fn names(secret: &str, text: &str) -> bool {
    let name = name(secret);
    let text = words(text);
    !name.is_empty() && text.windows(name.len()).any(|w| w == name.as_slice())
}

/// What may come just before the object's name in a plain guess, once any
/// article is set aside: "is **it** a teapot", "**host**: a teapot?".
const LEADS: &[&str] = &[
    "answer", "be", "guess", "host", "is", "it", "it's", "object", "that", "that's", "this",
];

/// Whether `text` plainly guesses `secret`: it ends with the name, and what
/// comes before only asks whether that is the object, as in "Host: is it a
/// teapot?". Stricter than [`names`], which also holds for "Is it a box of
/// chocolates?" when the secret is a box, so that code can call the guess
/// right whatever the host's model says.
pub fn guesses(secret: &str, text: &str) -> bool {
    let name = name(secret);
    let text: Vec<String> = text
        .replace('’', "'")
        // Apostrophes stay, so "a child's toy" is not "a toy".
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|w| w.trim_matches('\'').to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let Some(start) = text.len().checked_sub(name.len()) else {
        return false;
    };
    let (mut lead, said) = text.split_at(start);
    if name.is_empty() || !said.iter().map(|w| singular(w)).eq(name) {
        return false;
    }
    if let [rest @ .., pair, of] = lead
        && pair == "pair"
        && of == "of"
    {
        lead = rest;
    }
    if let [rest @ .., article] = lead
        && matches!(article.as_str(), "a" | "an" | "the")
    {
        lead = rest;
    }
    lead.last().is_none_or(|w| LEADS.contains(&w.as_str()))
}

/// Whether `text` gives the secret away: it names it, or holds its head
/// noun (the name's last word).
pub fn leaks(secret: &str, text: &str) -> bool {
    let Some(head) = name(secret).pop() else {
        return false;
    };
    names(secret, text) || words(text).contains(&head)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guess_names_the_object_whatever_its_case_article_or_number() {
        assert!(names("a teapot", "Host: is it a TEAPOT?"));
        assert!(names("a teapot", "Is it teapots?"));
        assert!(names("a rubber duck", "is it the rubber duck"));
        assert!(names("a pair of scissors", "Is it scissors?"));
        assert!(names("a box", "boxes?"));
        assert!(names("a strawberry", "strawberries!"));
        assert!(!names("a teapot", "Is it a kettle?"));
        assert!(!names("a rubber duck", "is it a duck?"));
        assert!(!names("a teapot", "is it a pot?"));
    }

    #[test]
    fn a_plain_guess_only_asks_whether_the_name_is_the_object() {
        assert!(guesses("a teapot", "Host: is it a TEAPOT?"));
        assert!(guesses("a teapot", "Teapot!"));
        assert!(guesses("a teapot", "Host, my guess is the teapot."));
        assert!(guesses("a teapot", "Could it be a teapot?"));
        assert!(guesses("a pair of scissors", "Is it a pair of scissors?"));
        assert!(guesses("a pair of scissors", "Is it scissors?"));
        assert!(guesses("a rubber duck", "is it a rubber duck"));
        assert!(guesses("a teapot", "It’s a 'teapot'!"));
        // These name it, but ask something else.
        assert!(!guesses("a box", "Is it a box of chocolates?"));
        assert!(!guesses("a box", "Does it come in a box?"));
        assert!(!guesses("a teapot", "Is it smaller than a teapot?"));
        assert!(!guesses("a teapot", "Is it a kettle or teapot?"));
        assert!(!guesses("a toy", "Is it a child's toy?"));
        assert!(!guesses("a duck", "Is it a rubber duck?"));
        assert!(!guesses("a teapot", "Is it a kettle?"));
        assert!(!guesses("a rubber duck", "duck"));
        assert!(!guesses("", "Is it?"));
    }

    #[test]
    fn a_line_leaks_the_head_noun() {
        assert!(leaks("a rubber duck", "Yes, ducks float."));
        assert!(leaks("a teapot", "Yes, a teapot is used for that."));
        assert!(!leaks("a teapot", "Yes."));
    }
}
