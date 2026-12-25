use clap::Parser;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = githarbor_cli::Cli::parse();
    if let Err(err) = githarbor_cli::run(cli).await {
        githarbor_cli::report(err.as_ref());
        std::process::exit(githarbor_cli::exit_code(err.as_ref()));
    }
}
