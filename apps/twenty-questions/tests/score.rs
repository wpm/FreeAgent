//! Scoring fixed game logs.

use free_agent_twenty_questions::classify::Kind;
use free_agent_twenty_questions::score::{Marks, Outcome, score};

const WON: &str = include_str!("logs/won.jsonl");
const UNFINISHED: &str = include_str!("logs/unfinished.jsonl");
const MARKS: &str = include_str!("logs/marks.yaml");

#[test]
fn scores_a_won_game() {
    let score = score(WON.as_bytes(), None).unwrap();
    assert_eq!(score.outcome, Outcome::Won);
    assert_eq!(score.questions, 4);
    // bob/1 and alice/2 were put two seconds apart.
    assert_eq!(score.talked_over, 1);
    assert_eq!(score.reconsidered, 2);
    // alice/2 asked bob/1's question again.
    assert_eq!(score.repeats, ["alice/2"]);
    assert_eq!(score.disagreements, None);
    assert_eq!(
        score.to_string(),
        "Outcome:       won in 4 questions
Talk-over:     1 questions to the host less than 5s apart; 2 drafts reconsidered
Wasted:        1 repeated questions (alice/2)
"
    );
}

#[test]
fn checks_the_host_against_hand_marks() {
    let marks: Marks = serde_yaml_ng::from_str(MARKS).unwrap();
    let score = score(WON.as_bytes(), Some(&marks)).unwrap();
    let disagreements = score.disagreements.as_ref().unwrap();
    let ids: Vec<&str> = disagreements.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(ids, ["alice/2", "bob/9"]);
    assert_eq!(disagreements[0].text, "Host: is it alive?");
    assert_eq!(disagreements[0].host.as_ref().unwrap().kind, Kind::Question);
    assert!(disagreements[1].host.is_none());
    let shown = score.to_string();
    assert!(shown.contains("Host eval:     2 disagreements with the marks"));
    assert!(shown.contains(
        r#"  alice/2 "Host: is it alive?": marked {"kind":"guess"}, host said {"addressed_to_host":true,"kind":"question","answer":"no"}"#
    ));
    assert!(shown.contains(r#"  bob/9 "": marked {"kind":"chatter"}, host said never classified"#));
}

#[test]
fn a_game_stopped_early_is_unfinished() {
    let score = score(UNFINISHED.as_bytes(), None).unwrap();
    assert_eq!(score.outcome, Outcome::Unfinished);
    assert_eq!(score.questions, 0);
    assert_eq!(score.reconsidered, 1);
    assert!(
        score
            .to_string()
            .starts_with("Outcome:       unfinished after 0 questions")
    );
}

#[test]
fn a_line_that_is_not_json_is_an_error() {
    let error = score("{\"event\":\"start\"}\nnot json\n".as_bytes(), None).unwrap_err();
    assert!(error.to_string().contains("line 2"));
}
