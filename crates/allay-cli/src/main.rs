//! The `allay` command line tool.

mod args;
mod devices;
mod discover;
mod local;
mod pair;
mod progress;
mod prompt;
mod receive;
mod send;

use std::process::ExitCode;

use args::Command;

/// Errors only ever reach the user as text.
type Failure = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    let command = match args::parse(lexopt::Parser::from_env()) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("allay: {error}\n\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    match command {
        Command::Help => println!("{}", args::USAGE),
        Command::Version => println!("allay {}", env!("CARGO_PKG_VERSION")),
        Command::Devices => return report(devices::list()),
        Command::Forget(name) => return report(devices::forget(&name)),
        Command::Address(name, address) => return report(devices::add_address(&name, &address)),
        Command::Nearby => return run(discover::nearby()),
        Command::Pair(options) => return run(pair::run(options)),
        Command::Send(options) => return run(send::run(options)),
        Command::Receive(options) => return run(receive::run(options)),
    }
    ExitCode::SUCCESS
}

/// Runs a command until it finishes or the user presses Ctrl+C. Interrupting
/// drops the command: a partly received transfer is then removed, or kept for
/// resuming if it came from a paired device.
fn run(command: impl Future<Output = Result<(), Failure>>) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("allay: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(async {
        tokio::select! {
            result = command => result,
            _ = tokio::signal::ctrl_c() => Err("interrupted".into()),
        }
    });
    // A prompt may still be blocked reading the terminal.
    runtime.shutdown_background();
    report(result)
}

fn report(result: Result<(), Failure>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("allay: {error}");
            ExitCode::FAILURE
        }
    }
}
