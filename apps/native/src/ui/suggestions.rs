use super::{array, string};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(crate) fn recipient_suggestions(accounts: &[Value], conversations: &[Value]) -> Vec<Value> {
    let own: HashSet<_> = accounts
        .iter()
        .map(|a| string(a, "email").to_lowercase())
        .collect();
    let mut positions = HashMap::<String, usize>::new();
    let mut ranked = Vec::<(Value, usize)>::new();
    for conversation in conversations {
        let messages = array(&conversation["messages"]);
        let envelopes = messages.iter().any(|m| {
            ["from", "to", "cc"]
                .iter()
                .any(|key| !array(&m[*key]).is_empty())
        });
        let sources = if envelopes {
            messages
        } else {
            std::slice::from_ref(conversation)
        };
        for source in sources {
            for address in ["from", "to", "cc"]
                .into_iter()
                .flat_map(|key| array(&source[key]))
            {
                let email = string(address, "email").trim();
                let key = email.to_lowercase();
                if key.is_empty() || own.contains(&key) {
                    continue;
                }
                let index = *positions.entry(key).or_insert_with(|| {
                    ranked.push((json!({"email":email,"name":string(address,"name")}), 0));
                    ranked.len() - 1
                });
                let (suggestion, count) = &mut ranked[index];
                *count += 1;
                if string(suggestion, "name").is_empty() && !string(address, "name").is_empty() {
                    suggestion["name"] = address["name"].clone();
                    suggestion["email"] = address["email"].clone();
                }
            }
        }
    }
    // Stable sort preserves first-seen order for equal counts, just as in the desktop picker.
    ranked.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    ranked.into_iter().map(|(address, _)| address).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranks_visible_envelopes_and_falls_back_to_summary_senders() {
        let accounts = [json!({"email":"me@example.com"})];
        let conversations = [
            json!({"from":[{"email":"unused@example.com"}],"messages":[
                {"from":[{"email":"a@example.net"}],"to":[{"email":"ME@example.com"},{"email":"b@example.net"}],"bcc":[{"email":"blind@example.com"}]},
                {"cc":[{"email":"B@EXAMPLE.NET","name":"Beta"}]}]}),
            json!({"from":[{"email":"c@example.org","name":"Charlie"}]}),
        ];
        assert_eq!(
            recipient_suggestions(&accounts, &conversations),
            vec![
                json!({"email":"B@EXAMPLE.NET","name":"Beta"}),
                json!({"email":"a@example.net","name":""}),
                json!({"email":"c@example.org","name":"Charlie"})
            ]
        );
    }
}
