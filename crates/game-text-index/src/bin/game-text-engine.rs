//! Standalone sibling executable for the native Game Text query and rule engine binary session.

use std::env;
use std::io::{self, BufWriter};
use std::process::ExitCode;

#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => run_session(),
        Some("--version" | "-V") if args.len() == 1 => {
            println!("game-text-engine {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") if args.len() == 1 => {
            println!(
                "game-text-engine {} — UE Shed native Game Text query & rule engine session\n\n\
                 Usage: game-text-engine [--version | --help]\n\
                 Reads binary engine frames on stdin and writes replies on stdout.",
                env!("CARGO_PKG_VERSION")
            );
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("game-text-engine: unexpected argument {other:?}");
            ExitCode::from(2)
        }
    }
}

fn run_session() -> ExitCode {
    game_text_index::session::size_shared_pool();
    let output = BufWriter::with_capacity(1 << 20, io::stdout());
    match game_text_index::session::serve(io::stdin().lock(), output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("game-text-engine: {error}");
            ExitCode::FAILURE
        }
    }
}
