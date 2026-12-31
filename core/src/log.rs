//! The run log: one JSON object per line. A run writes it with [`Logger`];
//! [`LoggedRun`] reads it back.

use std::cell::RefCell;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::time::SystemTime;

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Config, Dealt, Event};

#[derive(Serialize)]
struct Line<'a> {
    time: String,
    run: Uuid,
    #[serde(flatten)]
    event: &'a Event,
}

/// Something that watches a run's events as they happen, such as a front
/// end showing the messages. It sees every event, whether or not the log
/// could be written.
pub(crate) type Observer = Box<dyn Fn(&Event)>;

/// Writes events as they happen, on the run's one thread, each flushed at
/// once so a run that is killed loses none of them. The first write
/// error is kept, later events are dropped, and [`finish`](Self::finish)
/// reports it.
pub(crate) struct Logger {
    run: Uuid,
    out: RefCell<BufWriter<Box<dyn Write>>>,
    failed: RefCell<Option<io::Error>>,
    observers: Vec<Observer>,
}

impl Logger {
    pub(crate) fn new(run: Uuid, out: Box<dyn Write>) -> Self {
        Logger {
            run,
            out: RefCell::new(BufWriter::new(out)),
            failed: RefCell::new(None),
            observers: Vec::new(),
        }
    }

    pub(crate) fn observe(&mut self, observer: Observer) {
        self.observers.push(observer);
    }

    pub(crate) fn event(&self, event: Event) {
        for observer in &self.observers {
            observer(&event);
        }
        if self.failed.borrow().is_some() {
            return;
        }
        let line = Line {
            time: humantime::format_rfc3339_micros(SystemTime::now()).to_string(),
            run: self.run,
            event: &event,
        };
        let mut out = self.out.borrow_mut();
        let written = serde_json::to_writer(&mut *out, &line)
            .map_err(io::Error::from)
            .and_then(|()| out.write_all(b"\n"))
            .and_then(|()| out.flush());
        if let Err(e) = written {
            *self.failed.borrow_mut() = Some(e);
        }
    }

    /// Flushes the log, reporting the first error writing it.
    pub(crate) fn finish(self) -> io::Result<()> {
        match self.failed.into_inner() {
            Some(e) => Err(e),
            None => self.out.into_inner().flush(),
        }
    }
}

/// A line of a log, as [`LoggedRun`] reads it.
#[derive(Deserialize)]
struct Read {
    /// Only checked to be there: it marks the line as Free Agent's.
    #[serde(rename = "run")]
    _run: Uuid,
    #[serde(flatten)]
    event: Event,
}

/// A past run, read from its log: what it ran, and what happened.
#[derive(Clone, Debug)]
pub struct LoggedRun {
    /// The configuration the run used.
    pub config: Config,
    /// What each of the configuration's `players:` was dealt.
    pub deal: Vec<Dealt>,
    /// Every event, in order, from [`Event::Start`]. A run that stopped
    /// ends with [`Event::Stop`]; without one, the program was cut short.
    pub events: Vec<Event>,
}

impl LoggedRun {
    /// The run whose JSONL log is the file at `path`. A last line cut
    /// short, by a crash say, is dropped.
    ///
    /// # Errors
    ///
    /// When the file cannot be read, a line is not a Free Agent event, or
    /// the log does not begin with a `start` event that carries the run's
    /// configuration. The error names the file.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let log = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&log).with_context(|| format!("{} is not a Free Agent run log", path.display()))
    }

    fn parse(log: &[u8]) -> anyhow::Result<Self> {
        let mut events = Vec::new();
        let mut lines = log.split(|&byte| byte == b'\n').enumerate().peekable();
        while let Some((i, line)) = lines.next() {
            if line.trim_ascii().is_empty() {
                continue;
            }
            match serde_json::from_slice::<Read>(line) {
                Ok(read) => events.push(read.event),
                // Every whole line ends in a newline, so what follows the
                // last one is a line cut short.
                Err(e) if e.is_eof() && lines.peek().is_none() => {}
                Err(e) => {
                    return Err(e).with_context(|| format!("line {} is not an event", i + 1));
                }
            }
        }
        match events.first() {
            Some(Event::Start {
                config: Some(config),
                deal,
            }) => Ok(LoggedRun {
                config: Config::clone(config),
                deal: deal.clone(),
                events,
            }),
            Some(Event::Start { config: None, .. }) => {
                bail!("its start event has no configuration")
            }
            _ => bail!("it does not begin with a start event"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = r#"{"time":"2026-12-23T10:00:00Z","run":"00000000-0000-0000-0000-000000000001","event":"start","config":{"actors":{"b":{"kind":"k"},"a":{"kind":"k","temperature":0.2}}}}"#;
    const STOP: &str = r#"{"time":"2026-12-23T10:00:01Z","run":"00000000-0000-0000-0000-000000000001","event":"stop"}"#;

    fn error(log: &str) -> String {
        format!("{:#}", LoggedRun::parse(log.as_bytes()).unwrap_err())
    }

    #[test]
    fn reads_the_configuration_and_the_events() {
        let run = LoggedRun::parse(format!("{START}\n{STOP}\n").as_bytes()).unwrap();
        assert_eq!(run.config.actors.keys().collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!(run.config.actors["a"].settings["temperature"], 0.2);
        assert!(matches!(
            run.events[..],
            [Event::Start { .. }, Event::Stop { by: None }]
        ));
    }

    #[test]
    fn a_last_line_cut_short_is_dropped() {
        for cut in 1..STOP.len() {
            let log = format!("{START}\n{}", &STOP[..cut]);
            let run = LoggedRun::parse(log.as_bytes()).unwrap();
            assert_eq!(run.events.len(), 1, "cut at {cut}");
        }
    }

    #[test]
    fn other_files_are_refused_with_the_reason() {
        let old = START.split(r#","config""#).next().unwrap().to_owned() + "}";
        assert!(error(&old).contains("no configuration"));
        assert!(error(STOP).contains("does not begin with a start event"));
        assert!(error("").contains("does not begin with a start event"));
        assert!(error("{\"a\": 1}\n").contains("line 1 is not an event"));
        assert!(error(&format!("{START}\nhello\n{STOP}\n")).contains("line 2 is not an event"));
        // Cut short in the middle is not a crash's doing.
        assert!(error(&format!("{START}\n{}\n{STOP}\n", &STOP[..20])).contains("line 2"));
    }

    #[test]
    fn an_error_names_the_file() {
        let error = LoggedRun::load(Path::new("no/such.jsonl")).unwrap_err();
        assert!(format!("{error:#}").contains("no/such.jsonl"));
    }
}
