//! `free-agent-models`: pick an LLM for an actor from the command line,
//! proving the `model-discovery` crate end to end with Free Agent's
//! settings, catalog and keys. It prints a `ModelSpec` as YAML, ready to
//! paste into an actor's configuration.

use std::io::BufRead;
use std::path::PathBuf;
use std::time::SystemTime;

use anyhow::{Context as _, bail};
use clap::{Parser, Subcommand};
use free_agent::models;
use model_discovery::secret::KeyName;
use model_discovery::{
    Catalog, Endpoint, Files, Health, Http, Listing, ModelDiscovery, ModelSpec, Origin,
};
use secrecy::SecretString;

#[derive(Parser)]
#[command(version, about = "Choose an LLM for a Free Agent actor")]
struct Cli {
    /// The settings file: your endpoints and recent choices.
    #[arg(long, global = true)]
    settings: Option<PathBuf>,
    /// The model-list cache.
    #[arg(long, global = true)]
    cache: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the endpoints: built in, changed or added by you.
    Endpoints,
    /// Add an endpoint, or change one (a built-in one included).
    Add {
        name: String,
        base_url: String,
        /// The keychain entry or environment variable holding its key.
        #[arg(long)]
        key: Option<KeyName>,
    },
    /// Remove an endpoint. A built-in one stays removed across upgrades.
    Remove { name: String },
    /// Put a built-in endpoint back as this release has it.
    Reset { name: String },
    /// List an endpoint's models: the cached list at once, then a fresh one
    /// if the cache is stale.
    Models {
        endpoint: String,
        /// Fetch a fresh list even if the cached one is fresh.
        #[arg(long)]
        refresh: bool,
        /// Show what the provider says about each model.
        #[arg(long)]
        details: bool,
    },
    /// Fetch every endpoint's model list at once, and say how each is
    /// doing.
    Check,
    /// Ask a model for one token, to learn whether it answers. Costs a
    /// request.
    Ping { endpoint: String, model: String },
    /// Choose a model: remember it and print its spec as YAML.
    Select { endpoint: String, model: String },
    /// The models chosen before, most recent first.
    Recent,
    /// Store, check or remove an API key in the OS keychain.
    Key {
        #[command(subcommand)]
        action: KeyAction,
    },
}

#[derive(Subcommand)]
enum KeyAction {
    /// Where the key is: keychain, environment, or nowhere.
    Status { name: KeyName },
    /// Store the key read from standard input.
    Set { name: KeyName },
    /// Remove the key from the keychain.
    Remove { name: KeyName },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let storage = match (cli.settings, cli.cache, models::storage()) {
        (Some(settings), Some(cache), _) => Files::new(settings, cache),
        (settings, cache, Some(default)) => Files::new(
            settings.unwrap_or_else(|| default.settings().to_path_buf()),
            cache.unwrap_or_else(|| default.catalog().to_path_buf()),
        ),
        (_, _, None) => bail!(NO_FOLDER),
    };
    let catalog = Catalog::new(Http::new(models::keychain()), Catalog::DEFAULT_TTL);
    let mut discovery = ModelDiscovery::open(storage, catalog)?;
    let catalog = discovery.catalog().clone();
    let endpoint = |discovery: &ModelDiscovery<Files>, name: &str| -> anyhow::Result<Endpoint> {
        discovery
            .endpoint(name)
            .cloned()
            .with_context(|| format!("no endpoint named {name}: see `endpoints`"))
    };

    match cli.command {
        Command::Endpoints => {
            for entry in discovery.settings().endpoints.entries() {
                let origin = match entry.origin {
                    Origin::BuiltIn => "built in",
                    Origin::Changed => "changed",
                    Origin::Added => "added",
                };
                let key = entry
                    .endpoint
                    .key_name
                    .as_ref()
                    .map_or("no key".into(), |k| k.to_string());
                println!(
                    "{:12} {:56} {:20} {origin}",
                    entry.name, entry.endpoint.base_url, key
                );
            }
        }
        Command::Add {
            name,
            base_url,
            key,
        } => {
            discovery
                .settings_mut()
                .endpoints
                .add(name, Endpoint::new(base_url, key));
            discovery.save_settings()?;
        }
        Command::Remove { name } => {
            if !discovery.settings_mut().endpoints.remove(&name) {
                bail!("no endpoint named {name}");
            }
            discovery.save_settings()?;
        }
        Command::Reset { name } => {
            if !discovery.settings_mut().endpoints.reset(&name) {
                bail!("{name} is not a built-in endpoint");
            }
            discovery.save_settings()?;
        }
        Command::Models {
            endpoint: name,
            refresh,
            details,
        } => {
            let endpoint = endpoint(&discovery, &name)?;
            let cached = catalog.listing(&endpoint);
            let stale = cached.is_stale(catalog.ttl(), SystemTime::now());
            if cached.fetched_at.is_some() {
                print_listing(&cached, details);
            }
            if refresh || stale {
                eprintln!("fetching {} …", endpoint.url("models"));
                let fresh = catalog.refresh(&endpoint).await;
                if let Some(error) = fresh.error() {
                    bail!("{error}");
                }
                discovery.save_catalog()?;
                if fresh.models != cached.models || cached.fetched_at.is_none() {
                    print_listing(&fresh, details);
                } else {
                    eprintln!("(unchanged)");
                }
            }
        }
        Command::Check => {
            let endpoints: Vec<(String, Endpoint)> = discovery
                .settings()
                .endpoints
                .entries()
                .map(|e| (e.name.to_string(), e.endpoint.clone()))
                .collect();
            let refreshes = endpoints.iter().map(|(_, e)| catalog.refresh(e));
            let listings = futures::future::join_all(refreshes).await;
            discovery.save_catalog()?;
            for ((name, _), listing) in endpoints.iter().zip(listings) {
                let mark = match listing.health() {
                    Health::Healthy => "✓",
                    Health::Unchecked => "?",
                    _ if listing.has_gone_down() => "✗",
                    _ => "–",
                };
                let what = match listing.error() {
                    None => format!("{} models", listing.models.len()),
                    Some(error) => format!("{:?}: {error}", listing.health()),
                };
                println!("{mark} {name:12} {what}");
            }
        }
        Command::Ping {
            endpoint: name,
            model,
        } => {
            let spec = ModelSpec {
                endpoint: endpoint(&discovery, &name)?,
                model,
            };
            let took = Http::new(models::keychain()).ping(&spec).await?;
            println!("{} answered in {took:.2?}", spec.model);
        }
        Command::Select {
            endpoint: name,
            model,
        } => {
            let endpoint = endpoint(&discovery, &name)?;
            let mut listing = catalog.listing(&endpoint);
            if listing.model(&model).is_none() {
                listing = catalog.refresh(&endpoint).await;
                if let Some(error) = listing.error() {
                    bail!("{error}");
                }
                discovery.save_catalog()?;
            }
            if listing.model(&model).is_none() {
                bail!("{name} has no model {model}: see `models {name}`");
            }
            let spec = ModelSpec { endpoint, model };
            print!("{}", serde_yaml_ng::to_string(&spec)?);
            discovery.settings_mut().recent.remember(spec);
            discovery.save_settings()?;
        }
        Command::Recent => {
            for spec in discovery.settings().recent.iter() {
                println!("{:30} {}", spec.model, spec.endpoint.base_url);
            }
        }
        Command::Key { action } => match action {
            KeyAction::Status { name } => println!("{:?}", models::keychain().status(&name)),
            KeyAction::Set { name } => {
                eprintln!("paste the key for {name}, then press Enter:");
                let mut line = String::new();
                std::io::stdin().lock().read_line(&mut line)?;
                let key = SecretString::from(line.trim());
                // The line read is a plain copy of the key: wipe it.
                secrecy::zeroize::Zeroize::zeroize(&mut line);
                models::keychain().store(&name, &key)?;
            }
            KeyAction::Remove { name } => models::keychain().remove(&name)?,
        },
    }
    Ok(())
}

const NO_FOLDER: &str = "this platform has no settings folder: pass --settings and --cache";

/// Print `listing`'s models, one per line, with their age.
fn print_listing(listing: &Listing, details: bool) {
    if let Some(at) = listing.fetched_at {
        let age = SystemTime::now().duration_since(at).unwrap_or_default();
        let age = humantime::format_duration(std::time::Duration::from_secs(age.as_secs()));
        eprintln!(
            "{} models from {}, fetched {age} ago:",
            listing.models.len(),
            listing.endpoint.base_url
        );
    }
    for model in listing.models.iter() {
        if model.display_name() == model.id {
            println!("{}", model.id);
        } else {
            println!("{:40} {}", model.id, model.display_name());
        }
        if details {
            for line in model.details().lines() {
                println!("    {line}");
            }
        }
    }
}
