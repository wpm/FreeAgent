//! How far the run on screen is, for the toolbar.

use free_agent_types::{Event, Status};

/// How far a run is, from its events. Times are in milliseconds, on
/// whatever clock the caller uses.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// Whether there is a run at all.
    begun: bool,
    /// Where its game is, if it has said.
    text: Option<String>,
    /// When what `text` names ends at the latest.
    ends: Option<f64>,
    over: bool,
}

impl Progress {
    /// Takes in the run's next event, which happened at `now`; `None` if
    /// that is not known, and then nothing is counted down.
    pub fn event(&mut self, event: &Event, now: Option<f64>) {
        match event {
            Event::Start { .. } => {
                *self = Progress {
                    begun: true,
                    ..Self::default()
                };
            }
            Event::Log { data, .. } => {
                if let Some(status) = Status::read(data) {
                    let ends_in = status.ends_in_ms.map(|ms| ms as f64);
                    self.ends = now.zip(ends_in).map(|(now, ends_in)| now + ends_in);
                    self.text = Some(status.text);
                }
            }
            Event::Stop { .. } | Event::Error { .. } => self.finish(),
            Event::Send { .. } | Event::Deliver { .. } | Event::Timer { .. } => {}
        }
    }

    /// The run is over, whatever its events said.
    pub fn finish(&mut self) {
        self.over = true;
    }

    /// How it stands, such as `Turn 2 · Night`.
    pub fn text(&self) -> String {
        let state = match (self.begun, self.over) {
            (false, _) => return "No run yet".into(),
            (true, true) => Some("Ended"),
            (true, false) if self.text.is_none() => Some("Running"),
            (true, false) => None,
        };
        let parts: Vec<&str> = self.text.as_deref().into_iter().chain(state).collect();
        parts.join(" · ")
    }

    /// The time left at `now`, such as `1:05 left`, if it is limited and
    /// the run is not over.
    pub fn left(&self, now: f64) -> Option<String> {
        let ends = self.ends.filter(|_| !self.over)?;
        // Rounded up, so that it is 0:00 only once the time is up.
        let seconds = ((ends - now) / 1000.0).ceil().max(0.0);
        let (minutes, seconds) = ((seconds / 60.0).floor(), seconds % 60.0);
        Some(format!("{minutes}:{seconds:02} left"))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn event(json: serde_json::Value) -> Event {
        serde_json::from_value(json).unwrap()
    }

    fn status(json: serde_json::Value) -> Event {
        event(json!({ "event": "log", "actor": "env", "data": { "status": json } }))
    }

    #[test]
    fn counts_down_what_the_game_says_until_the_run_is_over() {
        let mut run = Progress::default();
        assert_eq!(run.text(), "No run yet");
        run.event(&event(json!({ "event": "start" })), Some(0.0));
        assert_eq!((run.text().as_str(), run.left(0.0)), ("Running", None));

        let night = json!({ "text": "Turn 1 · Night", "ends_in_ms": 65_000 });
        run.event(&status(night), Some(1000.0));
        assert_eq!(run.text(), "Turn 1 · Night");
        let left = |run: &Progress, now| run.left(now).unwrap();
        assert_eq!(left(&run, 1000.0), "1:05 left");
        assert_eq!(left(&run, 2001.0), "1:04 left");
        assert_eq!(left(&run, 65_999.0), "0:01 left");
        assert_eq!(left(&run, 99_000.0), "0:00 left");

        // The next has no limit, so the last one's is gone.
        run.event(&status(json!({ "text": "Turn 1 · Day" })), Some(2000.0));
        assert_eq!(run.left(2000.0), None);

        let night = json!({ "text": "Turn 2 · Night", "ends_in_ms": 65_000 });
        run.event(&status(night), Some(3000.0));
        run.event(
            &event(json!({ "event": "stop", "by": "env" })),
            Some(4000.0),
        );
        assert_eq!(run.text(), "Turn 2 · Night · Ended");
        assert_eq!(run.left(4000.0), None);

        run.event(&event(json!({ "event": "start" })), None);
        assert_eq!(run.text(), "Running");
        run.event(&status(json!({ "text": "On", "ends_in_ms": 1 })), None);
        assert_eq!(run.left(0.0), None);
    }
}
