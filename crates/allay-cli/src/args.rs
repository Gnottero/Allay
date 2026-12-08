use std::path::PathBuf;

use allay_net::{DEFAULT_PORT, Fingerprint};
use lexopt::prelude::*;

pub const USAGE: &str = "\
Usage:
  allay pair [--port PORT]          Wait for another device to pair
  allay pair ADDRESS                Pair with a waiting device
  allay devices                     List paired devices
  allay forget NAME                 Stop trusting a device
  allay receive [--dir DIR] [--port PORT] [--visible] [--once] [--yes]
  allay send [--fingerprint HEX] ADDRESS PATH...

ADDRESS is a host name or IP address, optionally followed by :PORT.

Receive options:
  -d, --dir DIR          Where to store files [default: current folder]
  -p, --port PORT        Port to listen on [default: 47657]
      --visible          Ask about offers from unpaired devices for 10 minutes
      --once             Exit after one transfer
  -y, --yes              Accept without asking, from anyone who can connect

Send options:
  -f, --fingerprint HEX  Send to this unpaired receiver

  -h, --help             Print this help
  -V, --version          Print the version";

pub enum Command {
    Help,
    Version,
    Pair(Pair),
    Devices,
    Forget(String),
    Send(Send),
    Receive(Receive),
}

pub struct Pair {
    pub address: Option<String>,
    pub port: u16,
}

pub struct Send {
    pub address: String,
    pub fingerprint: Option<Fingerprint>,
    pub paths: Vec<PathBuf>,
}

pub struct Receive {
    pub dir: PathBuf,
    pub port: u16,
    pub visible: bool,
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
        Value(name) if name == "pair" => parse_pair(parser),
        Value(name) if name == "devices" => match parser.next()? {
            None => Ok(Command::Devices),
            Some(other) => Err(other.unexpected()),
        },
        Value(name) if name == "forget" => parse_forget(parser),
        Value(name) if name == "send" => parse_send(parser),
        Value(name) if name == "receive" => parse_receive(parser),
        other => Err(other.unexpected()),
    }
}

fn parse_pair(mut parser: lexopt::Parser) -> Result<Command, lexopt::Error> {
    let mut options = Pair {
        address: None,
        port: DEFAULT_PORT,
    };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('p') | Long("port") => options.port = parser.value()?.parse()?,
            Short('h') | Long("help") => return Ok(Command::Help),
            Value(value) if options.address.is_none() => options.address = Some(value.string()?),
            other => return Err(other.unexpected()),
        }
    }
    Ok(Command::Pair(options))
}

fn parse_forget(mut parser: lexopt::Parser) -> Result<Command, lexopt::Error> {
    let name = match parser.next()? {
        Some(Value(value)) => value.string()?,
        Some(other) => return Err(other.unexpected()),
        None => return Err("missing the device's name".into()),
    };
    match parser.next()? {
        None => Ok(Command::Forget(name)),
        Some(other) => Err(other.unexpected()),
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
        visible: false,
        once: false,
        yes: false,
    };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('d') | Long("dir") => options.dir = parser.value()?.into(),
            Short('p') | Long("port") => options.port = parser.value()?.parse()?,
            Long("visible") => options.visible = true,
            Long("once") => options.once = true,
            Short('y') | Long("yes") => options.yes = true,
            Short('h') | Long("help") => return Ok(Command::Help),
            other => return Err(other.unexpected()),
        }
    }
    Ok(Command::Receive(options))
}
