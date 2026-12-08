//! Sending a snippet of text or a link.

use allay_proto::{MAX_TEXT_LEN, Message};
use tokio::io::{AsyncRead, AsyncWrite, ReadHalf, WriteHalf};

use crate::send::printable;
use crate::wire::{Reader, Writer};
use crate::{ANSWER_TIMEOUT, Error};

/// Offers `text` over `stream` and waits for the receiver to take it.
pub async fn send_text<S>(stream: S, sender: &str, text: &str) -> Result<(), Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if text.len() > MAX_TEXT_LEN {
        return Err(Error::Source(format!(
            "text is limited to {MAX_TEXT_LEN} bytes; send it as a file"
        )));
    }
    let (input, output) = tokio::io::split(stream);
    let mut reader = Reader::new(input);
    let mut writer = Writer::new(output);
    let message = Message::Text {
        sender: sender.to_owned(),
        text: text.to_owned(),
    };
    writer.message(&message).await?;
    writer.flush().await?;

    match reader.message(ANSWER_TIMEOUT).await? {
        Message::Complete => {
            let _ = writer.close().await;
            Ok(())
        }
        Message::Decline { reason } => Err(Error::Declined(printable(&reason))),
        _ => Err(Error::Protocol("unexpected reply".into())),
    }
}

/// Text waiting to be taken.
pub struct IncomingText<S> {
    pub(crate) reader: Reader<ReadHalf<S>>,
    pub(crate) writer: Writer<WriteHalf<S>>,
    pub(crate) sender: String,
    pub(crate) text: String,
}

impl<S: AsyncRead + AsyncWrite + Unpin> IncomingText<S> {
    /// What the sending device calls itself.
    pub fn sender(&self) -> &str {
        &self.sender
    }

    /// Tells the sender it arrived and returns it, exactly as sent. Pass it
    /// through [`displayable`] before showing it.
    pub async fn accept(mut self) -> String {
        // We have the text; losing the confirmation does not undo that.
        if self.writer.message(&Message::Complete).await.is_ok() {
            let _ = self.writer.close().await;
        }
        self.text
    }

    /// Refuses it.
    pub async fn decline(mut self, reason: &str) -> Result<(), Error> {
        let reason = reason.to_owned();
        self.writer.message(&Message::Decline { reason }).await?;
        self.writer.close().await?;
        self.reader.drain().await;
        Ok(())
    }
}

/// Text from a peer, made safe to show: line breaks and tabs stay, other control
/// characters and those that reorder text are removed.
pub fn displayable(text: &str) -> String {
    text.chars()
        .filter(|&c| matches!(c, '\n' | '\t') || !c.is_control())
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

/// The web link that `text` consists of, if it is one and nothing else. Only
/// such text may be opened: other schemes can reach local files and programs.
pub fn web_link(text: &str) -> Option<&str> {
    const MAX_LEN: usize = 2048;
    let link = text.trim();
    let host = ["http://", "https://"].iter().find_map(|scheme| {
        let start = link.get(..scheme.len())?;
        start
            .eq_ignore_ascii_case(scheme)
            .then(|| &link[scheme.len()..])
    })?;
    let plain =
        !link.chars().any(|c| c.is_whitespace() || c.is_control()) && displayable(link) == link;
    (plain && link.len() <= MAX_LEN && !host.is_empty() && !host.starts_with('/')).then_some(link)
}

#[cfg(test)]
mod tests {
    use super::{displayable, web_link};

    #[test]
    fn only_a_lone_web_link_can_be_opened() {
        assert_eq!(
            web_link(" https://a.org/x?y=1\n"),
            Some("https://a.org/x?y=1")
        );
        assert_eq!(web_link("HTTP://a.org"), Some("HTTP://a.org"));
        for other in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://a.org",
            "www.a.org",
            "-https://a.org",
            "https://",
            "https:///etc",
            "https://a.org and more",
            "see https://a.org",
            "https://a.org\u{202e}gpj",
            "https://a.org\x1b",
            "httpé://a.org",
        ] {
            assert_eq!(web_link(other), None, "{other:?}");
        }
        assert_eq!(web_link(&format!("https://{}", "a".repeat(3000))), None);
    }

    #[test]
    fn keeps_text_and_drops_tricks() {
        assert_eq!(displayable("a\n\tb è 日"), "a\n\tb è 日");
        assert_eq!(displayable("\x1b[2Jx\r\u{202e}gpj\u{7}"), "[2Jxgpj");
    }
}
