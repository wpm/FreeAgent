//! `twenty-questions`: Twenty Questions on the command line, headless.
//! The log is the only output.

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

use clap::Parser;
use free_agent::{Config, Environment};
use free_agent_twenty_questions::build;

#[derive(Parser)]
#[command(
    version,
    about = "Play Twenty Questions: a host and players who are all LLM prompts"
)]
struct Cli {
    /// The game's configuration file.
    config: PathBuf,
    /// Where to write the JSONL log, or `-` for standard output.
    #[arg(long)]
    log: PathBuf,
}

// Actors run concurrently on one thread; see `Environment::start`.
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::load(&cli.config)?;
    let out: Box<dyn Write> = if cli.log.as_os_str() == "-" {
        Box::new(std::io::stdout())
    } else {
        Box::new(File::create(&cli.log)?)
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
