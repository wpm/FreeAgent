//! `twenty-questions`: Twenty Questions on the command line, headless.
//!
//! - `twenty-questions game.yaml --log game.jsonl` plays a game. The log
//!   is the only output.
//! - `twenty-questions score game.jsonl [--marks marks.yaml]` scores a
//!   finished game from its log.

use std::fs::File;
use std::io::{BufReader, Write};
use std::path::PathBuf;

use anyhow::Context as _;
use clap::{Parser, Subcommand};
use free_agent::{Config, Episode};
use free_agent_twenty_questions::build;
use free_agent_twenty_questions::score::{Marks, score};

#[derive(Parser)]
#[command(
    version,
    about = "Play Twenty Questions: a host and players who are all LLM prompts",
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// The game's configuration file.
    #[arg(required = true)]
    config: Option<PathBuf>,
    /// Where to write the JSONL log, or `-` for standard output.
    #[arg(long, required = true)]
    log: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// Score a finished game from its JSONL log.
    Score {
        /// The game's log.
        log: PathBuf,
        /// Hand marks of the host's classifications, by message id (YAML),
        /// to check the host against.
        #[arg(long)]
        marks: Option<PathBuf>,
    },
}

// Actors run concurrently on one thread; see `Episode::start`.
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Score { log, marks }) => {
            let marks: Option<Marks> = match marks {
                Some(path) => {
                    let text = std::fs::read_to_string(&path)
                        .with_context(|| format!("reading {}", path.display()))?;
                    Some(
                        serde_yaml_ng::from_str(&text)
                            .with_context(|| format!("parsing {}", path.display()))?,
                    )
                }
                None => None,
            };
            let file = File::open(&log).with_context(|| format!("reading {}", log.display()))?;
            print!("{}", score(BufReader::new(file), marks.as_ref())?);
            Ok(())
        }
        None => {
            // Both are required when there is no subcommand.
            let (Some(config), Some(log)) = (cli.config, cli.log) else {
                unreachable!("clap requires a configuration and a log");
            };
            play(&config, &log).await
        }
    }
}

async fn play(config: &std::path::Path, log: &std::path::Path) -> anyhow::Result<()> {
    let config = Config::load(config, free_agent_twenty_questions::DEFAULTS)?;
    let out: Box<dyn Write> = if log.as_os_str() == "-" {
        Box::new(std::io::stdout())
    } else {
        Box::new(File::create(log)?)
    };
    let episode = Episode::from_config(&config, build, out)?;
    episode
        .start(async {
            // If Ctrl-C cannot be watched, only an actor can stop the run.
            if tokio::signal::ctrl_c().await.is_err() {
                std::future::pending::<()>().await;
            }
        })
        .await
}
