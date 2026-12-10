use serde_json::Value;

/// Combine a drain batch so a single provider operation can update multiple screens once.
#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Updates {
    pub accounts: bool,
    pub mailbox: bool,
    pub drafts: bool,
    pub reader: bool,
}

impl Updates {
    pub fn from_events(events: &[Value], reader_account: Option<&str>) -> Self {
        let mut updates = Self::default();
        for event in events {
            match event["type"].as_str() {
                Some("accounts") => {
                    updates.accounts = true;
                    updates.mailbox = true;
                    updates.drafts = true;
                }
                Some("changed") => {
                    updates.mailbox = true;
                    updates.drafts = true;
                    updates.reader |= reader_account.is_some_and(|id| {
                        event["accountId"]
                            .as_str()
                            .is_none_or(|account| account == id)
                    });
                }
                Some("submissions" | "sendFinished" | "held") => {
                    updates.drafts = true;
                    updates.mailbox |= event["type"] == "sendFinished";
                }
                Some("encryption") => {
                    updates.drafts = true;
                    updates.mailbox = true;
                }
                _ => {}
            }
        }
        updates
    }
}

/// A reader can survive under an overlay. A newly opened reader always gets its own request.
pub(super) struct ReaderRefresh<K> {
    active: Option<K>,
    pending: bool,
}

impl<K> Default for ReaderRefresh<K> {
    fn default() -> Self {
        Self {
            active: None,
            pending: false,
        }
    }
}
impl<K: Copy + Eq> ReaderRefresh<K> {
    pub fn start(&mut self, reader: K) -> bool {
        if self.active == Some(reader) {
            self.pending = true;
            return false;
        }
        self.active = Some(reader);
        self.pending = false;
        true
    }

    pub fn finish(&mut self, reader: K) -> Option<bool> {
        if self.active != Some(reader) {
            return None;
        }
        self.active = None;
        Some(std::mem::take(&mut self.pending))
    }
}

#[cfg(test)]
mod tests {
    use super::{ReaderRefresh, Updates};
    use serde_json::json;

    #[test]
    fn held_and_failed_sends_refresh_an_open_draft_list() {
        for event in [
            json!({"type":"held","held":[]}),
            json!({"type":"sendFinished","error":"Send failed"}),
            json!({"type":"submissions"}),
        ] {
            assert!(Updates::from_events(&[event], None).drafts);
        }
    }

    #[test]
    fn account_and_thread_changes_reach_the_affected_screens() {
        let events = [
            json!({"type":"accounts","accounts":[]}),
            json!({"type":"changed","accountId":"studio"}),
        ];
        assert_eq!(
            Updates::from_events(&events, Some("studio")),
            Updates {
                accounts: true,
                mailbox: true,
                drafts: true,
                reader: true
            }
        );
        assert!(!Updates::from_events(&events, Some("personal")).reader);
        assert!(Updates::from_events(&[json!({"type":"changed"})], Some("studio")).reader);
    }

    #[test]
    fn live_reader_refresh_coalesces_bursts_and_ignores_outdated_completions() {
        let mut requests = ReaderRefresh::default();
        assert!(requests.start(1));
        assert!(!requests.start(1));
        assert_eq!(requests.finish(1), Some(true));
        assert!(requests.start(1));
        assert!(requests.start(2));
        assert!(!requests.start(2));
        assert_eq!(requests.finish(1), None);
        assert_eq!(requests.finish(2), Some(true));
        assert!(requests.start(2));
        assert_eq!(requests.finish(2), Some(false));
    }
}
