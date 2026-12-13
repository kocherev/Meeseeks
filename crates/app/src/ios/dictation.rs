#[derive(Default, Clone, Copy)]
pub(crate) enum Dictation {
    #[default]
    Idle,
    Recording(u64),
    Finishing {
        id: u64,
        send: bool,
    },
}

impl Dictation {
    pub fn id(self) -> Option<u64> {
        match self {
            Self::Idle => None,
            Self::Recording(id) | Self::Finishing { id, .. } => Some(id),
        }
    }

    pub fn start(&mut self, id: u64) {
        *self = Self::Recording(id);
    }

    pub fn live(self, id: u64) -> bool {
        self.id() == Some(id)
    }

    pub fn stop(&mut self, send: bool) -> bool {
        let Self::Recording(id) = *self else {
            return false;
        };
        *self = Self::Finishing { id, send };
        true
    }

    pub fn finish(&mut self, id: u64, success: bool) -> bool {
        self.live(id)
            && matches!(std::mem::take(self), Self::Finishing { send: true, .. })
            && success
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_send_sends_a_final_transcript() {
        for (request, success, expected) in [
            (false, true, false),
            (true, false, false),
            (true, true, true),
        ] {
            let mut session = Dictation::default();
            session.start(42);
            assert!(!session.finish(41, true));
            assert!(session.live(42));
            assert!(session.stop(request));
            assert!(!session.stop(!request));
            assert_eq!(session.finish(42, success), expected);
            assert!(!session.live(42));
            assert!(!session.finish(42, true));
        }
    }
}
