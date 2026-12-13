//! `mecha-vault-relay`: what mecha starts to reach the vault. All of it
//! is `mecha_vault::relay`; this reads the one flag and hands over the
//! standard streams.

use clap::Parser;
use mecha_vault::relay;
use std::path::PathBuf;
use std::process::ExitCode;

/// Speaks to the vault for mecha, over the standard streams. mecha
/// starts it; it is not a command to run by hand.
#[derive(Parser)]
#[command(name = "mecha-vault-relay", version)]
struct Cli {
    /// The vault's socket. The default is where the vault always is.
    #[arg(long, default_value = relay::SOCKET)]
    socket: PathBuf,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let stdin = std::io::stdin();
    // Not the locked handle: answers are written from more than one
    // thread, a whole line at a time.
    match relay::serve(stdin.lock(), std::io::stdout(), &cli.socket) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mecha-vault-relay: {e}");
            ExitCode::FAILURE
        }
    }
}
