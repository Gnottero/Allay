use std::path::PathBuf;

use allay_net::{DEFAULT_PORT, Fingerprint};
use lexopt::prelude::*;

pub const USAGE: &str = "\
Usage:
  allay receive [--dir DIR] [--port PORT] [--once] [--yes]
  allay send --fingerprint HEX ADDRESS PATH...

ADDRESS is a host name or IP address, optionally followed by :PORT.

Receive options:
  -d, --dir DIR          Where to store files [default: current folder]
  -p, --port PORT        Port to listen on [default: 47657]
      --once             Exit after one offer
  -y, --yes              Accept without asking, from anyone who can connect

Send options:
  -f, --fingerprint HEX  Fingerprint shown by the receiver

  -h, --help             Print this help
  -V, --version          Print the version";

pub enum Command {
    Help,
    Version,
    Send(Send),
    Receive(Receive),
}

pub struct Send {
    pub address: String,
    pub fingerprint: Fingerprint,
    pub paths: Vec<PathBuf>,
}

pub struct Receive {
    pub dir: PathBuf,
    pub port: u16,
    pub once: bool,
    pub yes: bool,
}

pub fn parse(mut parser: lexopt::Parser) -> Result<Command, lexopt::Error> {
    let Some(first) = parser.next()? else {
        return Ok(Command::Help);
    };
    match first {
        Short('h') | Long("help") => Ok(Command::Help),
        Short('V') | Long("version") => Ok(Command::Version),
        Value(name) if name == "send" => parse_send(parser),
        Value(name) if name == "receive" => parse_receive(parser),
        other => Err(other.unexpected()),
    }
}

fn parse_send(mut parser: lexopt::Parser) -> Result<Command, lexopt::Error> {
    let mut fingerprint = None;
    let mut address = None;
    let mut paths = Vec::new();

    while let Some(arg) = parser.next()? {
        match arg {
            Short('f') | Long("fingerprint") => fingerprint = Some(parser.value()?.parse()?),
            Short('h') | Long("help") => return Ok(Command::Help),
            Value(value) if address.is_none() => address = Some(value.string()?),
            Value(value) => paths.push(value.into()),
            other => return Err(other.unexpected()),
        }
    }

    let address = address.ok_or("missing the receiver's address")?;
    let fingerprint = fingerprint.ok_or("missing --fingerprint")?;
    if paths.is_empty() {
        return Err("nothing to send".into());
    }
    Ok(Command::Send(Send {
        address,
        fingerprint,
        paths,
    }))
}

fn parse_receive(mut parser: lexopt::Parser) -> Result<Command, lexopt::Error> {
    let mut options = Receive {
        dir: PathBuf::from("."),
        port: DEFAULT_PORT,
        once: false,
        yes: false,
    };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('d') | Long("dir") => options.dir = parser.value()?.into(),
            Short('p') | Long("port") => options.port = parser.value()?.parse()?,
            Long("once") => options.once = true,
            Short('y') | Long("yes") => options.yes = true,
            Short('h') | Long("help") => return Ok(Command::Help),
            other => return Err(other.unexpected()),
        }
    }
    Ok(Command::Receive(options))
}
