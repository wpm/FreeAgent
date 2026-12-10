use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use free_agent::config::Config;

#[derive(Parser)]
#[command(
    version,
    about = "Run self-directed agents that talk by sending messages"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the agents a YAML configuration describes, until one stops the run.
    Run {
        /// The configuration file.
        config: PathBuf,
        /// Where to write the JSONL log; standard output if absent.
        #[arg(long)]
        log: Option<PathBuf>,
    },
}

// Agents run concurrently on one thread; see `Environment::start`.
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Run { config, log } => {
            let config = Config::load(&config)?;
            let out: Box<dyn Write + Send> = match log {
                Some(path) => Box::new(BufWriter::new(File::create(path)?)),
                None => Box::new(std::io::stdout()),
            };
            let env = config.environment(out)?;
            let stopper = env.stopper();
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    stopper.stop();
                }
            });
            env.start().await
        }
    }
}
