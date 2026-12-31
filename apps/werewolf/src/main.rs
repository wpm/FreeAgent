//! `werewolf`: Werewolf on the command line, headless.
//!
//! `werewolf game.yaml --log game.jsonl` plays a game. The log is the only
//! output.

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

use clap::Parser;
use free_agent::Config;

#[derive(Parser)]
#[command(
    version,
    about = "Play Werewolf: werewolves hide among villagers, who must find them"
)]
struct Cli {
    /// The game's configuration file.
    config: PathBuf,
    /// Where to write the JSONL log, or `-` for standard output.
    #[arg(long)]
    log: PathBuf,
}

// Actors run concurrently on one thread; see `Episode::start`.
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::load(&cli.config, free_agent_werewolf::DEFAULTS)?;
    let log: Box<dyn Write> = if cli.log.as_os_str() == "-" {
        Box::new(std::io::stdout())
    } else {
        Box::new(File::create(&cli.log)?)
    };
    free_agent_werewolf::episode(&config, log)?
        .start(async {
            // If Ctrl-C cannot be watched, only an actor can stop the run.
            if tokio::signal::ctrl_c().await.is_err() {
                std::future::pending::<()>().await;
            }
        })
        .await
}
