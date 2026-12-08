//! The `wisp` command line tool.

use std::process::ExitCode;

const USAGE: &str = "\
Usage: wisp [OPTIONS]

Options:
  -h, --help     Print this help
  -V, --version  Print the version";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();

    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] | ["-h" | "--help"] => println!("{USAGE}"),
        ["-V" | "--version"] => println!("wisp {}", env!("CARGO_PKG_VERSION")),
        _ => {
            eprintln!("wisp: unknown arguments\n\n{USAGE}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
