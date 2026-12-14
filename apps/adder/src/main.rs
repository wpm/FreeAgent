//! `adder`: Adder on the command line.

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use free_agent::{Config, Environment};
use free_agent_adder::build;

#[derive(Parser)]
#[command(
    version,
    about = "Run Adder: an asker sends numbers to an adder, which answers with their sum"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the actors a YAML configuration describes, until one stops the run.
    Run {
        /// The configuration file.
        config: PathBuf,
        /// Where to write the JSONL log; standard output if absent.
        #[arg(long)]
        log: Option<PathBuf>,
    },
}

// Actors run concurrently on one thread; see `Environment::start`.
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Run { config, log } => {
            let config = Config::load(&config)?;
            let out: Box<dyn Write> = match log {
                Some(path) => Box::new(File::create(path)?),
                None => Box::new(std::io::stdout()),
            };
            let env = Environment::from_config(&config, build, out)?;
            env.start(async {
                // If Ctrl-C cannot be watched, only an actor can stop the run.
                if tokio::signal::ctrl_c().await.is_err() {
                    std::future::pending::<()>().await;
                }
            })
            .await
        }
    }
}
