use std::path::PathBuf;

use allay_net::{DEFAULT_PORT, Fingerprint};
use lexopt::prelude::*;

pub const USAGE: &str = "\
Usage:
  allay pair [--port PORT]          Wait for another device to pair
  allay pair ADDRESS                Pair with a waiting device
  allay devices                     List paired devices
  allay nearby                      Look for devices on this network
  allay address NAME ADDRESS        Remember where a device can be reached
  allay forget NAME                 Stop trusting a device
  allay receive [--dir DIR] [--port PORT] [--visible] [--once] [--yes]
  allay send [--fingerprint HEX] TO PATH...
  allay send [--fingerprint HEX] TO --text TEXT

TO is the name of a paired device, or an ADDRESS: a host name or IP address,
optionally followed by :PORT.

Receive options:
  -d, --dir DIR          Where to store files [default: current folder]
  -p, --port PORT        Port to listen on [default: 47657]
      --visible          Ask about offers from unpaired devices for 10 minutes
      --once             Exit after one transfer
  -y, --yes              Accept without asking, from anyone who can connect

Send options:
  -f, --fingerprint HEX  Send to this unpaired receiver
  -t, --text TEXT        Send a snippet of text or a link instead of files

  -h, --help             Print this help
  -V, --version          Print the version";

pub enum Command {
    Help,
    Version,
    Pair(Pair),
    Devices,
    Forget(String),
    Address(String, String),
    Nearby,
    Send(Send),
    Receive(Receive),
}

pub struct Pair {
    pub address: Option<String>,
    pub port: u16,
}

pub struct Send {
    pub to: String,
    pub fingerprint: Option<Fingerprint>,
    pub content: Content,
}

pub enum Content {
    Files(Vec<PathBuf>),
    Text(String),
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
        Value(name) if name == "devices" => end(parser, Command::Devices),
        Value(name) if name == "nearby" => end(parser, Command::Nearby),
        Value(name) if name == "address" => {
            let name = word(&mut parser, "the device's name")?;
            let address = word(&mut parser, "the address")?;
            end(parser, Command::Address(name, address))
        }
        Value(name) if name == "forget" => {
            let name = word(&mut parser, "the device's name")?;
            end(parser, Command::Forget(name))
        }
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

/// The next argument, which must be a plain value.
fn word(parser: &mut lexopt::Parser, what: &str) -> Result<String, lexopt::Error> {
    match parser.next()? {
        Some(Value(value)) => value.string(),
        Some(other) => Err(other.unexpected()),
        None => Err(format!("missing {what}").into()),
    }
}

/// Returns `command` if no arguments are left.
fn end(mut parser: lexopt::Parser, command: Command) -> Result<Command, lexopt::Error> {
    match parser.next()? {
        None => Ok(command),
        Some(other) => Err(other.unexpected()),
    }
}

fn parse_send(mut parser: lexopt::Parser) -> Result<Command, lexopt::Error> {
    let mut fingerprint = None;
    let mut to = None;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut text = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Short('f') | Long("fingerprint") => fingerprint = Some(parser.value()?.parse()?),
            Short('t') | Long("text") => text = Some(parser.value()?.string()?),
            Short('h') | Long("help") => return Ok(Command::Help),
            Value(value) if to.is_none() => to = Some(value.string()?),
            Value(value) => paths.push(value.into()),
            other => return Err(other.unexpected()),
        }
    }

    let to = to.ok_or("missing the receiver")?;
    let content = match text {
        Some(text) if paths.is_empty() => Content::Text(text),
        Some(_) => return Err("send either text or files".into()),
        None if paths.is_empty() => return Err("nothing to send".into()),
        None => Content::Files(paths),
    };
    Ok(Command::Send(Send {
        to,
        fingerprint,
        content,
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
