//! Names for players that a configuration gives only by number.

/// The cast of cryptography, one for each letter, with Kim, Liam, Quinn,
/// Uma, Xavier and Zoe where it has no name.
pub const NAMES: [&str; 26] = [
    "Alice", "Bob", "Carol", "Dave", "Eve", "Frank", "Grace", "Heidi", "Ivan", "Judy", "Kim",
    "Liam", "Mallory", "Niaj", "Olivia", "Peggy", "Quinn", "Rupert", "Sybil", "Trent", "Uma",
    "Victor", "Walter", "Xavier", "Yves", "Zoe",
];

/// Names without end, no two alike: [`NAMES`] in order, and after `Zoe`,
/// `Alice2` and so on.
pub fn names() -> impl Iterator<Item = String> {
    (1..).flat_map(|round| {
        NAMES.iter().map(move |name| {
            if round == 1 {
                (*name).to_owned()
            } else {
                format!("{name}{round}")
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_a_name_for_each_letter_and_then_they_are_numbered() {
        let initials: String = NAMES.iter().filter_map(|n| n.chars().next()).collect();
        assert_eq!(initials, "ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        let names: Vec<String> = names().take(53).collect();
        assert_eq!(names[25..27], ["Zoe", "Alice2"]);
        assert_eq!(names[51..], ["Zoe2", "Alice3"]);
    }
}
