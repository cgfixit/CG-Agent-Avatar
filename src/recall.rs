//! The chat field's history of sent messages. Up and Down step through it as
//! a shell does: Up stashes the draft and shows the newest message, then older
//! ones; Down steps back and finally restores the draft. A recalled message
//! only fills the field, so Return sends it through the usual checks.

use std::collections::VecDeque;

/// How many sent messages Up can reach; older ones are dropped.
pub const MAX_RECALL: usize = 50;

/// Messages sent this run, oldest first, and where Up and Down have reached.
/// It lives only in memory, on the main thread, and is gone when the app quits.
#[derive(Debug, Default)]
pub struct Recall {
    sent: VecDeque<String>,
    /// The index in `sent` that the field shows, while stepping.
    at: Option<usize>,
    /// The field's text before the first Up, which Down past the newest restores.
    draft: String,
}

impl Recall {
    /// Records a message accepted for sending, trimmed, and ends any stepping.
    /// A blank message is ignored, and a repeat of the newest is kept once.
    pub fn sent(&mut self, message: &str) {
        let message = message.trim();
        if message.is_empty() {
            return;
        }
        self.at = None;
        self.draft.clear();
        if self.sent.back().is_some_and(|newest| newest == message) {
            return;
        }
        if self.sent.len() == MAX_RECALL {
            self.sent.pop_front();
        }
        self.sent.push_back(message.to_owned());
    }

    /// Up: the message one older than the field shows, or the newest when the
    /// field holds a draft. A recalled message the user has edited counts as a
    /// draft. `None` leaves the field alone: nothing is sent yet, or the field
    /// already shows the oldest.
    pub fn older(&mut self, field: &str) -> Option<String> {
        let at = match self.at.filter(|&at| self.sent[at] == field) {
            Some(0) => return None,
            Some(at) => at - 1,
            None => {
                let newest = self.sent.len().checked_sub(1)?;
                self.draft = field.to_owned();
                newest
            }
        };
        self.at = Some(at);
        Some(self.sent[at].clone())
    }

    /// Down: the message one newer than the field shows, then the draft. `None`
    /// leaves the field alone, so a draft or an edited message is never replaced.
    pub fn newer(&mut self, field: &str) -> Option<String> {
        let at = self.at.filter(|&at| self.sent[at] == field)?;
        if at + 1 < self.sent.len() {
            self.at = Some(at + 1);
            Some(self.sent[at + 1].clone())
        } else {
            self.at = None;
            Some(std::mem::take(&mut self.draft))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(messages: &[&str]) -> Recall {
        let mut recall = Recall::default();
        for message in messages {
            recall.sent(message);
        }
        recall
    }

    #[test]
    fn up_walks_newest_to_oldest_and_stops_there() {
        let mut recall = with(&["first", "second", "third"]);
        assert_eq!(recall.older("").as_deref(), Some("third"));
        assert_eq!(recall.older("third").as_deref(), Some("second"));
        assert_eq!(recall.older("second").as_deref(), Some("first"));
        assert_eq!(recall.older("first"), None);
        // Still at the oldest: Down goes forward from there.
        assert_eq!(recall.newer("first").as_deref(), Some("second"));
    }

    #[test]
    fn down_past_the_newest_restores_the_draft() {
        let mut recall = with(&["first", "second"]);
        assert_eq!(recall.older("half typed").as_deref(), Some("second"));
        assert_eq!(recall.older("second").as_deref(), Some("first"));
        assert_eq!(recall.newer("first").as_deref(), Some("second"));
        assert_eq!(recall.newer("second").as_deref(), Some("half typed"));
        // Back on the draft, Down has nothing more to show.
        assert_eq!(recall.newer("half typed"), None);
    }

    #[test]
    fn an_edited_message_is_never_replaced() {
        let mut recall = with(&["first", "second"]);
        assert_eq!(recall.older("").as_deref(), Some("second"));
        assert_eq!(recall.newer("second, but longer"), None);
        // Up starts over and keeps the edit as the draft.
        assert_eq!(
            recall.older("second, but longer").as_deref(),
            Some("second")
        );
        assert_eq!(
            recall.newer("second").as_deref(),
            Some("second, but longer")
        );
    }

    #[test]
    fn nothing_to_recall_leaves_the_field_alone() {
        let mut recall = Recall::default();
        assert_eq!(recall.older("typed"), None);
        assert_eq!(recall.newer("typed"), None);
        let mut recall = with(&["only"]);
        assert_eq!(recall.newer(""), None);
    }

    #[test]
    fn a_repeated_message_is_kept_once() {
        let mut recall = with(&["again", "again", "other", "again"]);
        assert_eq!(recall.older("").as_deref(), Some("again"));
        assert_eq!(recall.older("again").as_deref(), Some("other"));
        assert_eq!(recall.older("other").as_deref(), Some("again"));
        assert_eq!(recall.older("again"), None);
    }

    #[test]
    fn blank_messages_are_ignored_and_others_trimmed() {
        let mut recall = with(&["  padded \n", " \t "]);
        assert_eq!(recall.older("").as_deref(), Some("padded"));
        assert_eq!(recall.older("padded"), None);
    }

    #[test]
    fn only_the_newest_messages_are_kept() {
        let messages: Vec<String> = (0..=MAX_RECALL).map(|n| format!("message {n}")).collect();
        let mut recall = Recall::default();
        for message in &messages {
            recall.sent(message);
        }
        let mut field = String::new();
        let mut reached = Vec::new();
        while let Some(older) = recall.older(&field) {
            reached.push(older.clone());
            field = older;
        }
        assert_eq!(reached.len(), MAX_RECALL);
        assert_eq!(reached.first().map(String::as_str), Some("message 50"));
        assert_eq!(reached.last().map(String::as_str), Some("message 1"));
    }

    #[test]
    fn sending_ends_stepping_and_drops_the_draft() {
        let mut recall = with(&["first", "second"]);
        assert_eq!(recall.older("draft").as_deref(), Some("second"));
        assert_eq!(recall.older("second").as_deref(), Some("first"));
        recall.sent("first");
        assert_eq!(recall.newer("first"), None);
        assert_eq!(recall.older("").as_deref(), Some("first"));
        assert_eq!(recall.newer("first").as_deref(), Some(""));
    }
}
