//! The `allay` command line tool.

mod args;
mod control;
mod daemon;
mod devices;
mod discover;
mod doctor;
mod history;
mod intake;
mod local;
mod pair;
mod progress;
mod progress_report;
mod prompt;
mod receive;
mod send;
mod service;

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
        Command::Forget(name) => return run(async move { devices::forget(&name).await }),
        Command::Address(name, address) => return report(devices::add_address(&name, &address)),
        Command::History { all } => return report(history::show(all)),
        Command::Nearby => return run(discover::nearby()),
        Command::Doctor { port } => return run(doctor::run(port)),
        Command::Pair(options) => return run(pair::run(options)),
        Command::Send(options) => return run(send::run(options)),
        Command::Receive(options) => return run(receive::run(options)),
        // Handles signals itself: being stopped is how it ends normally.
        Command::Daemon(options) => return execute(daemon::run(options)),
        Command::Status => return run(service::status()),
        Command::Answer(id, accept) => return run(service::answer(id, accept)),
        Command::Visible(on) => return run(service::visible(on)),
    }
    ExitCode::SUCCESS
}

/// Runs a command until it finishes or the user presses Ctrl+C. Interrupting
/// drops the command: a partly received transfer is then removed, or kept for
/// resuming if it came from a paired device.
fn run(command: impl Future<Output = Result<(), Failure>>) -> ExitCode {
    execute(async {
        tokio::select! {
            result = command => result,
            _ = tokio::signal::ctrl_c() => Err("interrupted".into()),
        }
    })
}

fn execute(command: impl Future<Output = Result<(), Failure>>) -> ExitCode {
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
    let result = runtime.block_on(command);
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
