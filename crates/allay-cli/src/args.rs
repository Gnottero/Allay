use std::path::PathBuf;

use allay_net::{DEFAULT_PORT, Fingerprint};
use lexopt::prelude::*;

pub const USAGE: &str = "\
Usage:
  allay pair [--port PORT]          Wait for another device to pair
  allay pair ADDRESS                Pair with a waiting device
  allay devices                     List paired devices
  allay history [--all]             What was sent and received lately
  allay nearby                      Look for devices on this network
  allay address NAME ADDRESS        Remember where a device can be reached
  allay forget NAME                 Stop trusting a device
  allay doctor [--port PORT]        Look for what commonly goes wrong
  allay daemon [--dir DIR] [--port PORT]
                                    Run the service that receives in the background
  allay status                      What the service is doing
  allay accept NUMBER               Let a waiting request in
  allay reject NUMBER               Turn it away
  allay visible [off]               Let unpaired devices ask for 10 minutes
  allay receive [--dir DIR] [--port PORT] [--visible] [--once] [--yes]
  allay send [--fingerprint HEX] TO PATH...
  allay send [--fingerprint HEX] TO --text TEXT
  allay send --to TO --to TO... PATH...
  allay send --to TO --to TO... --text TEXT
                                    Send to several at once
  allay send --pick PATH...         Choose paired devices in a launcher
  allay send --pick --text TEXT

TO is the name of a paired device, or an ADDRESS: a host name or IP address,
optionally followed by :PORT.

The service stores files in the download folder unless --dir is given.

Receive options:
  -d, --dir DIR          Where to store files [default: current folder]
  -p, --port PORT        Port to listen on [default: 47657]
      --visible          Ask about offers from unpaired devices for 10 minutes
      --once             Exit after one transfer
  -y, --yes              Accept without asking, from anyone who can connect

Send options:
  -f, --fingerprint HEX  Send to this unpaired receiver
      --to TO            A receiver; repeat for several
  -t, --text TEXT        Send a snippet of text or a link instead of files
      --pick             Choose in a launcher or dialog, and notify the outcome

  -h, --help             Print this help
  -V, --version          Print the version";

pub enum Command {
    Help,
    Version,
    Pair(Pair),
    Devices,
    History { all: bool },
    Forget(String),
    Address(String, String),
    Nearby,
    Doctor { port: u16 },
    Send(Send),
    Receive(Receive),
    Daemon(Daemon),
    Status,
    Answer(u32, bool),
    Visible(bool),
}

pub struct Daemon {
    pub dir: Option<PathBuf>,
    pub port: u16,
}

pub struct Pair {
    pub address: Option<String>,
    /// For waiting; `None` means the default, or the service's.
    pub port: Option<u16>,
}

pub struct Send {
    /// The receivers; none means to ask with a launcher.
    pub to: Vec<String>,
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
        Value(name) if name == "doctor" => match parser.next()? {
            None => Ok(Command::Doctor { port: DEFAULT_PORT }),
            Some(Short('p') | Long("port")) => {
                let port = parser.value()?.parse()?;
                end(parser, Command::Doctor { port })
            }
            Some(other) => Err(other.unexpected()),
        },
        Value(name) if name == "history" => match parser.next()? {
            None => Ok(Command::History { all: false }),
            Some(Long("all")) => end(parser, Command::History { all: true }),
            Some(other) => Err(other.unexpected()),
        },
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
        Value(name) if name == "daemon" => parse_daemon(parser),
        Value(name) if name == "status" => end(parser, Command::Status),
        Value(name) if name == "accept" => parse_answer(parser, true),
        Value(name) if name == "reject" => parse_answer(parser, false),
        Value(name) if name == "visible" => match parser.next()? {
            None => Ok(Command::Visible(true)),
            Some(Value(value)) if value == "off" => end(parser, Command::Visible(false)),
            Some(other) => Err(other.unexpected()),
        },
        other => Err(other.unexpected()),
    }
}

fn parse_pair(mut parser: lexopt::Parser) -> Result<Command, lexopt::Error> {
    let mut options = Pair {
        address: None,
        port: None,
    };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('p') | Long("port") => options.port = Some(parser.value()?.parse()?),
            Short('h') | Long("help") => return Ok(Command::Help),
            Value(value) if options.address.is_none() => options.address = Some(value.string()?),
            other => return Err(other.unexpected()),
        }
    }
    Ok(Command::Pair(options))
}

fn parse_answer(mut parser: lexopt::Parser, accept: bool) -> Result<Command, lexopt::Error> {
    let number = word(&mut parser, "the request's number")?;
    let number = number.parse().map_err(|_| "not a request number")?;
    end(parser, Command::Answer(number, accept))
}

fn parse_daemon(mut parser: lexopt::Parser) -> Result<Command, lexopt::Error> {
    let mut options = Daemon {
        dir: None,
        port: DEFAULT_PORT,
    };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('d') | Long("dir") => options.dir = Some(parser.value()?.into()),
            Short('p') | Long("port") => options.port = parser.value()?.parse()?,
            Short('h') | Long("help") => return Ok(Command::Help),
            other => return Err(other.unexpected()),
        }
    }
    Ok(Command::Daemon(options))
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
    let mut pick = false;
    let mut to: Vec<String> = Vec::new();
    // The receiver, unless picking or given with --to, then the paths.
    let mut values = Vec::new();
    let mut text = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Short('f') | Long("fingerprint") => fingerprint = Some(parser.value()?.parse()?),
            Short('t') | Long("text") => text = Some(parser.value()?.string()?),
            Long("pick") => pick = true,
            Long("to") => {
                let receiver = parser.value()?.string()?;
                if to.contains(&receiver) {
                    return Err(format!("{receiver} is named twice").into());
                }
                to.push(receiver);
            }
            Short('h') | Long("help") => return Ok(Command::Help),
            Value(value) => values.push(value),
            other => return Err(other.unexpected()),
        }
    }

    let mut values = values.into_iter();
    if pick && fingerprint.is_some() {
        return Err("--pick offers paired devices only".into());
    }
    if pick && !to.is_empty() {
        return Err("--pick and --to both say where to send".into());
    }
    if !pick && to.is_empty() {
        to.push(values.next().ok_or("missing the receiver")?.string()?);
    }
    if fingerprint.is_some() && to.len() > 1 {
        return Err("--fingerprint belongs to one receiver".into());
    }
    let paths: Vec<PathBuf> = values.map(PathBuf::from).collect();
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
