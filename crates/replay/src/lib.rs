//! Client-side ordering for one conversation's immutable, gap-free event stream.
//! Authenticate the stream and match the conversation before using its cursor.

use std::num::NonZeroU64;

/// Highest sequence committed with the local view. Zero means no events yet.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cursor(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Duplicate,
    Apply { next: Cursor },
    ReplayAfter(Cursor),
}

impl Cursor {
    /// The caller commits the event and the next cursor in the same transaction.
    /// A gap leaves the cursor unchanged so an interrupted replay can start over.
    pub fn classify(self, sequence: NonZeroU64) -> Decision {
        let incoming = sequence.get();
        if incoming <= self.0 {
            Decision::Duplicate
        } else if incoming - self.0 == 1 {
            Decision::Apply {
                next: Self(incoming),
            }
        } else {
            Decision::ReplayAfter(self)
        }
    }
}
