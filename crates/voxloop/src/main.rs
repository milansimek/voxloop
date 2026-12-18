use clap::Parser;
use voxloop::cli::{Cli, run};

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let code = run(cli).await;
    if code != 0 {
        std::process::exit(code);
    }
}
