use chrono::DateTime;
use serde_json::Value;
use std::sync::Arc;

pub(super) fn ordered(mut messages: Vec<Value>) -> Vec<Arc<Value>> {
    messages.sort_by_cached_key(|m| {
        m["receivedAt"]
            .as_str()
            .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
    });
    messages.into_iter().map(Arc::new).collect()
}

pub(super) fn expanded_after_refresh(
    old: &[Arc<Value>],
    expanded: Option<usize>,
    new: &[Arc<Value>],
) -> Option<usize> {
    if let Some(previous) = expanded.and_then(|i| old.get(i)) {
        new.iter()
            .position(|m| m["id"] == previous["id"])
            .or_else(|| new.len().checked_sub(1))
    } else if old.is_empty() || new.len() == 1 {
        new.len().checked_sub(1)
    } else {
        None
    }
}

pub(super) fn reply_target(messages: &[Arc<Value>]) -> Option<&Value> {
    messages
        .iter()
        .rev()
        .find(|m| m["keywords"]["$draft"] != true)
        .map(Arc::as_ref)
}

pub(super) fn same_body(old: &Value, new: &Value) -> bool {
    [
        "id",
        "accountId",
        "html",
        "text",
        "preview",
        "attachments",
        "security",
        "protectedRevision",
    ]
    .iter()
    .all(|key| old[key] == new[key])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(id: &str, day: u8) -> Value {
        json!({"id":id, "receivedAt":format!("2026-03-{day:02}T00:00:00Z"), "text":"Garden update"})
    }

    #[test]
    fn arrival_preserves_the_open_message_and_refreshes_the_reply_target() {
        let old = ordered(vec![message("selected", 2)]);
        let mut selected = message("selected", 2);
        selected["keywords"] = json!({"$seen":true});
        let mut draft = message("draft", 4);
        draft["keywords"] = json!({"$draft":true});
        let new = ordered(vec![
            message("reply", 3),
            draft,
            selected,
            message("older", 1),
        ]);
        assert_eq!(expanded_after_refresh(&old, Some(0), &new), Some(1));
        assert!(same_body(&old[0], &new[1]));
        assert_eq!(reply_target(&new).unwrap()["id"], "reply");
        assert_eq!(expanded_after_refresh(&new, None, &new), None);
        let remaining = ordered(vec![message("other", 5)]);
        assert_eq!(expanded_after_refresh(&new, Some(1), &remaining), Some(0));
        assert_eq!(expanded_after_refresh(&new, None, &remaining), Some(0));
        assert_eq!(expanded_after_refresh(&remaining, Some(0), &[]), None);
    }

    #[test]
    fn body_and_protection_changes_invalidate_the_render() {
        let original = message("selected", 2);
        for (key, value) in [
            ("html", json!("<p>New text</p>")),
            ("attachments", json!([{"cid":"garden"}])),
            ("security", json!({"state":"locked"})),
            ("protectedRevision", json!("2")),
        ] {
            let mut changed = original.clone();
            changed[key] = value;
            assert!(!same_body(&original, &changed));
        }
    }
}
