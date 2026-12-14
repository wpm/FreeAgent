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
    fn a_line_leaks_the_head_noun() {
        assert!(leaks("a rubber duck", "Yes, ducks float."));
        assert!(leaks("a teapot", "Yes, a teapot is used for that."));
        assert!(!leaks("a teapot", "Yes."));
    }
}
