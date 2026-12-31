use anyhow::Result;
use clap::Parser;

mod cli;

#[derive(Parser)]
#[command(name = "fedivers", about = "Serveur ActivityPub fedivers et outils de gestion")]
struct Root {
    #[command(subcommand)]
    command: Option<cli::Command>,
}

#[tokio::main]
async fn main() -> Result<()> {
    match Root::parse().command {
        None => fedivers_server::serve().await,
        Some(command) => cli::run(command).await,
    }
}
