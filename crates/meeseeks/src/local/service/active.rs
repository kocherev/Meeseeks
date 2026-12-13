//! A partial reply is transient. Only a ledger event can complete a job.
use meeseeks_device::{Activity, FRAGMENT_LIMIT, Fragment};
use std::io::{self, Write};
use std::sync::{Arc, OnceLock};
use tokio::sync::watch;

#[derive(Clone)]
pub(super) struct Active {
    pub id: i64,
    pub context_revision: i64,
    pub history_reads: u8,
    pub library_calls: u8,
    pub library_receipt: Option<super::library::WriteReceipt>,
    pub computer_calls: u8,
    pub computer_pending: Option<watch::Receiver<()>>,
    pub delegating: bool,
    pub task_device: Option<String>,
    pub withdrawal: Option<&'static str>,
    pub cancel: watch::Sender<bool>,
    binding: Arc<OnceLock<(String, String)>>,
    text: watch::Sender<String>,
    pub activity: watch::Sender<Activity>,
    private_bytes: Option<usize>,
}

impl Active {
    pub fn start(id: i64, context_revision: i64) -> (Self, watch::Receiver<bool>) {
        let (cancel, rx) = watch::channel(false);
        (
            Self {
                id,
                context_revision,
                history_reads: 0,
                library_calls: 0,
                library_receipt: None,
                computer_calls: 0,
                computer_pending: None,
                delegating: false,
                task_device: None,
                withdrawal: None,
                cancel,
                binding: Arc::default(),
                text: watch::channel(String::new()).0,
                activity: watch::channel(Activity::Thinking).0,
                private_bytes: None,
            },
            rx,
        )
    }

    pub fn bind(&self, thread: &str, turn: &str) {
        self.binding
            .set((thread.into(), turn.into()))
            .expect("One turn per job");
    }

    pub fn accepts(&self, thread: &str, turn: &str) -> bool {
        self.withdrawal.is_none()
            && !self.cancel.is_closed()
            && !*self.cancel.borrow()
            && self
                .binding
                .get()
                .is_some_and(|(t, u)| t == thread && u == turn)
    }

    // Apply the same byte bound without streaming an unverified structured answer.
    pub fn withhold(&mut self) {
        self.private_bytes = Some(0);
    }

    pub fn withdraw(&mut self, confirmation: Option<&'static str>) {
        self.withdrawal = confirmation;
        self.withhold();
        self.text.send_replace(String::new());
        if confirmation.is_none() {
            self.cancel.send_replace(true);
        }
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
        if self.private_bytes.is_some() {
            return None;
        }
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
        let written = self
            .private_bytes
            .unwrap_or_else(|| self.text.borrow().len());
        if written + bytes.len() > 2 * 1024 * 1024 {
            return Err(io::Error::other("Reply exceeded the device limit."));
        }
        if let Some(count) = &mut self.private_bytes {
            *count += bytes.len();
        } else {
            self.text.send_modify(|text| text.push_str(fragment));
        }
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
    fn a_late_writer_cannot_publish_a_withdrawn_fragment() {
        let (mut active, cancelled) = Active::start(2, 0);
        let mut writer = active.clone();
        writer.write_all(b"early").unwrap();
        assert_eq!(active.suffix(None).unwrap().text, "early");
        active.withdraw(None);
        assert!(*cancelled.borrow());
        writer.write_all(b"late").unwrap();
        assert!(active.suffix(None).is_none());
    }

    #[test]
    fn a_structured_reply_stays_private_even_for_a_streaming_client() {
        let (mut active, _) = Active::start(7, 0);
        active.withhold();
        let (_, live) = active.follow(None);
        active.write_all(b"unverified").unwrap();
        assert!(!live.has_changed().unwrap());
        assert!(active.suffix(None).is_none());
        assert!(active.write_all(&vec![b'x'; 2 * 1024 * 1024]).is_err());
    }

    #[test]
    fn a_stream_subscriber_catches_a_fragment_before_it_starts_waiting() {
        let (mut active, _) = Active::start(4, 0);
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
        let (mut active, _) = Active::start(4, 0);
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
