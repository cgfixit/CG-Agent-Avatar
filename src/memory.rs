//! Follow-up memory for Direct Ollama. Each finished exchange (the message
//! the user typed and the words the model wrote) is kept so the next message
//! can refer back to it: "and what about X?" works instead of starting cold.
//!
//! It lives only in memory, for the running process. It is bounded by count
//! and by characters, and **New Chat**, a backend switch, or quitting forgets
//! it. Web lookup results are never stored: only the user's own message and
//! the model's answer, without the notes Avatar appends.

use std::collections::VecDeque;

/// Most earlier exchanges sent along with a new message.
pub const MAX_EXCHANGES: usize = 6;
/// Most characters of all remembered text together, so a long conversation
/// cannot crowd the current message out of the model's context.
pub const MAX_CHARS: usize = 16_000;
/// Most characters kept of either side of one exchange.
pub const MAX_PART_CHARS: usize = 4_000;

/// One finished turn: what the user sent and what the model answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exchange {
    pub user: String,
    pub assistant: String,
}

impl Exchange {
    fn chars(&self) -> usize {
        self.user.chars().count() + self.assistant.chars().count()
    }
}

/// The remembered conversation. `epoch` changes whenever it is forgotten, so
/// a reply that was already in flight at that moment is not written back.
#[derive(Debug, Default)]
pub struct Memory {
    exchanges: VecDeque<Exchange>,
    epoch: u64,
}

impl Memory {
    /// The exchanges to send with the next message, oldest first, and the
    /// epoch to hand back to [`Memory::remember`] when its reply finishes.
    pub fn recall(&self) -> (u64, Vec<Exchange>) {
        (self.epoch, self.exchanges.iter().cloned().collect())
    }

    /// Keeps a finished exchange, unless the conversation was forgotten since
    /// `epoch` was recalled or either side is blank. Each side is clipped to
    /// [`MAX_PART_CHARS`]; the oldest exchanges go first to stay within
    /// [`MAX_EXCHANGES`] and [`MAX_CHARS`]. Returns whether it was kept.
    pub fn remember(&mut self, epoch: u64, user: &str, assistant: &str) -> bool {
        if epoch != self.epoch {
            return false;
        }
        let (user, assistant) = (user.trim(), assistant.trim());
        if user.is_empty() || assistant.is_empty() {
            return false;
        }
        self.exchanges.push_back(Exchange {
            user: clip(user),
            assistant: clip(assistant),
        });
        let mut total: usize = self.exchanges.iter().map(Exchange::chars).sum();
        while self.exchanges.len() > MAX_EXCHANGES || total > MAX_CHARS {
            let Some(oldest) = self.exchanges.pop_front() else {
                break;
            };
            total -= oldest.chars();
        }
        true
    }

    /// Forgets everything, including any reply still on its way.
    pub fn forget(&mut self) {
        self.exchanges.clear();
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// How many earlier exchanges the next message will carry.
    pub fn len(&self) -> usize {
        self.exchanges.len()
    }

    pub fn is_empty(&self) -> bool {
        self.exchanges.is_empty()
    }
}

fn clip(text: &str) -> String {
    match text.char_indices().nth(MAX_PART_CHARS) {
        None => text.to_string(),
        Some((cut, _)) => format!("{}…", &text[..cut]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_in_order_and_forgets_on_request() {
        let mut memory = Memory::default();
        let (epoch, earlier) = memory.recall();
        assert!(earlier.is_empty());
        assert!(memory.remember(epoch, " what is rust? ", "A language.\n"));
        assert!(memory.remember(epoch, "who made it?", "Graydon Hoare."));
        let (_, earlier) = memory.recall();
        assert_eq!(
            earlier,
            [
                Exchange {
                    user: "what is rust?".into(),
                    assistant: "A language.".into()
                },
                Exchange {
                    user: "who made it?".into(),
                    assistant: "Graydon Hoare.".into()
                },
            ]
        );
        memory.forget();
        assert!(memory.is_empty());
        assert_eq!(memory.recall().1, []);
    }

    #[test]
    fn a_reply_in_flight_when_forgotten_is_not_written_back() {
        let mut memory = Memory::default();
        let (epoch, _) = memory.recall();
        memory.forget();
        assert!(!memory.remember(epoch, "old question", "old answer"));
        assert!(memory.is_empty());
        let (epoch, _) = memory.recall();
        assert!(memory.remember(epoch, "new question", "new answer"));
        assert_eq!(memory.len(), 1);
    }

    #[test]
    fn blank_sides_are_not_remembered() {
        let mut memory = Memory::default();
        let (epoch, _) = memory.recall();
        assert!(!memory.remember(epoch, "hi", " \n"));
        assert!(!memory.remember(epoch, "", "hello"));
        assert!(memory.is_empty());
    }

    #[test]
    fn oldest_exchanges_go_first_past_the_count() {
        let mut memory = Memory::default();
        for i in 0..MAX_EXCHANGES + 2 {
            let (epoch, _) = memory.recall();
            memory.remember(epoch, &format!("q{i}"), &format!("a{i}"));
        }
        let (_, earlier) = memory.recall();
        assert_eq!(earlier.len(), MAX_EXCHANGES);
        assert_eq!(earlier[0].user, "q2");
        assert_eq!(
            earlier[MAX_EXCHANGES - 1].user,
            format!("q{}", MAX_EXCHANGES + 1)
        );
    }

    #[test]
    fn long_parts_are_clipped_and_the_total_stays_bounded() {
        let mut memory = Memory::default();
        let long = "é".repeat(MAX_PART_CHARS + 10);
        let (epoch, _) = memory.recall();
        assert!(memory.remember(epoch, &long, &long));
        let (_, earlier) = memory.recall();
        assert_eq!(earlier[0].user.chars().count(), MAX_PART_CHARS + 1);
        assert!(earlier[0].assistant.ends_with('…'));
        for _ in 0..4 {
            let (epoch, _) = memory.recall();
            memory.remember(epoch, &long, &long);
        }
        let (_, earlier) = memory.recall();
        let total: usize = earlier.iter().map(Exchange::chars).sum();
        assert!(total <= MAX_CHARS, "{total}");
        // Exactly at the edge nothing is clipped.
        let edge = "x".repeat(MAX_PART_CHARS);
        assert_eq!(clip(&edge), edge);
    }
}
