//! A partial reply is transient. Only a ledger event can complete a job.
use meeseeks_device::{FRAGMENT_LIMIT, Fragment};
use std::io::{self, Write};
use tokio::sync::watch;

#[derive(Clone)]
pub(super) struct Active {
    pub id: i64,
    pub cancel: watch::Sender<bool>,
    text: watch::Sender<String>,
}

impl Active {
    pub fn start(id: i64) -> (Self, watch::Receiver<bool>) {
        let (cancel, rx) = watch::channel(false);
        (
            Self {
                id,
                cancel,
                text: watch::channel(String::new()).0,
            },
            rx,
        )
    }

    pub fn follow(
        &self,
        seen: Option<(i64, usize)>,
    ) -> (Option<Fragment>, watch::Receiver<String>) {
        // Subscribe first so a write between the read and the wait is visible.
        let progress = self.text.subscribe();
        (self.suffix(seen), progress)
    }

    fn suffix(&self, seen: Option<(i64, usize)>) -> Option<Fragment> {
        let text = self.text.borrow();
        let offset = seen
            .filter(|&(id, n)| id == self.id && text.is_char_boundary(n))
            .map_or(0, |(_, n)| n);
        (text.len() > offset).then(|| Fragment {
            id: self.id,
            offset,
            text: text[offset..text.floor_char_boundary(offset + FRAGMENT_LIMIT)].to_owned(),
        })
    }
}

impl Write for Active {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let fragment = std::str::from_utf8(bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if self.text.borrow().len() + bytes.len() > 2 * 1024 * 1024 {
            return Err(io::Error::other("Reply exceeded the device limit."));
        }
        self.text.send_modify(|text| text.push_str(fragment));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_subscriber_catches_a_fragment_before_it_starts_waiting() {
        let (mut active, _) = Active::start(4);
        let (first, progress) = active.follow(None);
        assert!(first.is_none());
        write!(active, "draft").unwrap();
        active.flush().unwrap();
        assert!(progress.has_changed().unwrap());
        let (next, current) = active.follow(None);
        assert_eq!(next.unwrap().text, "draft");
        assert!(!current.has_changed().unwrap());
    }

    #[test]
    fn resume_a_large_fragment_on_a_unicode_boundary() {
        let (mut active, _) = Active::start(4);
        let prefix = "x".repeat(FRAGMENT_LIMIT - 1);
        write!(active, "{prefix}🌊End").unwrap();
        let first = active.suffix(None).unwrap();
        assert_eq!(first.text.len(), prefix.len());
        let last = active.suffix(Some((4, first.text.len()))).unwrap();
        assert_eq!(last.offset, prefix.len());
        assert_eq!(last.text, "🌊End");
        assert!(
            active
                .suffix(Some((4, last.offset + last.text.len())))
                .is_none()
        );
    }
}
