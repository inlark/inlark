//! The native editor keeps byte ranges for inline styles. The service receives regular
//! multipart/alternative content. Marked sections let a resumed draft replace its signature
//! without rewriting quoted mail or the writer's paragraph.
use scraper::{ElementRef, Html};
use serde_json::{Value, json};
use std::ops::Range;

pub fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
pub fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or_default()
}
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn lines(text: &str) -> String {
    escape(text).replace('\n', "<br>")
}
#[derive(Clone, Debug, PartialEq)]
pub enum Style {
    Bold,
    Italic,
    Link(String),
}
#[derive(Clone)]
struct Mark {
    range: Range<usize>,
    style: Style,
}

#[derive(Default, Clone)]
pub struct Body {
    pub text: String,
    marks: Vec<Mark>,
}
impl Body {
    pub fn edit(&mut self, next: String) {
        if next == self.text {
            return;
        }
        let start = next
            .chars()
            .zip(self.text.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum::<usize>();
        let suffix = next[start..]
            .chars()
            .rev()
            .zip(self.text[start..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum::<usize>();
        let old_end = self.text.len() - suffix;
        let new_end = next.len() - suffix;
        for mark in &mut self.marks {
            let from = mark.range.start;
            let to = mark.range.end;
            mark.range.start = if from <= start {
                from
            } else if from >= old_end {
                new_end + from - old_end
            } else {
                start
            };
            mark.range.end = if to < start {
                to
            } else if to >= old_end {
                new_end + to - old_end
            } else {
                start
            };
        }
        self.marks.retain(|m| !m.range.is_empty());
        self.text = next;
    }

    pub fn toggle(&mut self, range: Range<usize>, style: Style) {
        if range.is_empty() {
            return;
        }
        let same_kind =
            |m: &Mark| std::mem::discriminant(&m.style) == std::mem::discriminant(&style);
        let remove = self
            .marks
            .iter()
            .any(|m| m.style == style && m.range.start <= range.start && m.range.end >= range.end);
        let mut next = Vec::new();
        for m in self.marks.drain(..) {
            if !same_kind(&m) || m.range.end <= range.start || m.range.start >= range.end {
                next.push(m);
                continue;
            }
            if m.range.start < range.start {
                next.push(Mark {
                    range: m.range.start..range.start,
                    style: m.style.clone(),
                });
            }
            if m.range.end > range.end {
                next.push(Mark {
                    range: range.end..m.range.end,
                    style: m.style,
                });
            }
        }
        if !remove {
            next.push(Mark { range, style })
        }
        self.marks = next;
    }
    fn fragment(&self, range: Range<usize>, preview: bool) -> String {
        let mut points = vec![range.start, range.end];
        for m in &self.marks {
            for p in [m.range.start, m.range.end] {
                if range.contains(&p) {
                    points.push(p)
                }
            }
        }
        points.sort_unstable();
        points.dedup();
        let mut out = String::new();
        for pair in points.windows(2) {
            let mut chunk = escape(&self.text[pair[0]..pair[1]]);
            for m in self.marks.iter().filter(|m| m.range.contains(&pair[0])) {
                chunk = match &m.style {
                    Style::Bold => format!("<strong>{chunk}</strong>"),
                    Style::Italic => format!("<em>{chunk}</em>"),
                    Style::Link(_) if preview => format!("<u>{chunk}</u>"),
                    Style::Link(url) => format!("<a href=\"{}\">{chunk}</a>", escape(url)),
                };
            }
            out.push_str(&chunk);
        }
        out
    }
    pub fn html(&self, preview: bool) -> String {
        let mut out = String::new();
        let mut offset = 0;
        let mut list = false;
        for line in self.text.split('\n') {
            if let Some(item) = line.strip_prefix("• ") {
                if !list {
                    out.push_str("<ul>");
                    list = true
                }
                let from = offset + line.len() - item.len();
                out.push_str(&format!(
                    "<li>{}</li>",
                    self.fragment(from..offset + line.len(), preview)
                ));
            } else {
                if list {
                    out.push_str("</ul>");
                    list = false
                }
                out.push_str("<p>");
                out.push_str(&self.fragment(offset..offset + line.len(), preview));
                out.push_str("</p>");
            }
            offset += line.len() + 1;
        }
        if list {
            out.push_str("</ul>")
        }
        out
    }
}
fn read_element(el: ElementRef<'_>, out: &mut Body, depth: usize) {
    // Limit stack use for arbitrary imported HTML.
    if depth > 100 {
        return;
    }
    let tag = el.value().name();
    if matches!(tag, "script" | "style" | "head" | "template" | "noscript") {
        return;
    }
    if tag == "br" {
        out.text.push('\n');
        return;
    }
    let block = matches!(
        tag,
        "div" | "p" | "blockquote" | "li" | "tr" | "ul" | "ol" | "section" | "h1" | "h2" | "h3"
    );
    if block && !out.text.is_empty() && !out.text.ends_with('\n') {
        out.text.push('\n')
    }
    if tag == "li" {
        out.text.push_str("• ")
    }
    let start = out.text.len();
    for child in el.children() {
        if let Some(text) = child.value().as_text() {
            out.text.push_str(&text.text)
        } else if let Some(el) = ElementRef::wrap(child) {
            read_element(el, out, depth + 1)
        }
    }
    let style = match tag {
        "strong" | "b" => Some(Style::Bold),
        "em" | "i" => Some(Style::Italic),
        "a" => el
            .attr("href")
            .filter(|s| safe_link(s))
            .map(|s| Style::Link(s.to_owned())),
        _ => None,
    };
    if let Some(style) = style {
        if start < out.text.len() {
            out.marks.push(Mark {
                range: start..out.text.len(),
                style,
            })
        }
    }
    if block && !out.text.is_empty() && !out.text.ends_with('\n') {
        out.text.push('\n')
    }
}
// Each authored paragraph is one editable line, including empty ones. Preserve the final
// newline and UTF-8 mark offsets across a save/reopen, independently of HTML whitespace.
fn authored_body(section: ElementRef<'_>) -> Body {
    let mut body = Body::default();
    let mut first = true;
    for block in section.child_elements() {
        let lines: Vec<_> = if block.value().name() == "ul" {
            block.child_elements().collect()
        } else {
            vec![block]
        };
        for line in lines {
            if !first {
                body.text.push('\n')
            }
            first = false;
            if line.value().name() == "li" {
                body.text.push_str("• ")
            }
            for child in line.children() {
                if let Some(t) = child.value().as_text() {
                    body.text.push_str(&t.text)
                } else if let Some(el) = ElementRef::wrap(child) {
                    read_element(el, &mut body, 0)
                }
            }
        }
    }
    body
}

fn parse_body(html: &str) -> Body {
    let mut body = Body::default();
    read_element(Html::parse_fragment(html).root_element(), &mut body, 0);
    body
}
pub fn plain(html: &str) -> String {
    parse_body(html).text.trim_end_matches('\n').to_string()
}
pub fn safe_link(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    ["https://", "http://", "mailto:"]
        .iter()
        .any(|p| value.starts_with(p) && value.len() > p.len())
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

#[derive(Default, Clone)]
pub struct Section {
    pub html: String,
    pub text: String,
}
#[derive(Default)]
pub struct Document {
    pub body: Body,
    pub signature: Section,
    pub quote: Section,
    // Preserve arbitrary imported HTML until its author edits it in HTML mode.
    pub source: Option<String>,
    pub original: Option<(String, String)>,
}
impl Document {
    pub fn resume(draft: &Value) -> Self {
        let html = s(draft, "html");
        let dom = Html::parse_fragment(html);
        let root = dom.root_element();
        let sections: Vec<_> = root.child_elements().collect();
        if sections
            .first()
            .is_some_and(|e| e.attr("data-inlark-body").is_some())
        {
            let mut doc = Self {
                body: authored_body(sections[0]),
                ..Default::default()
            };
            for el in &sections[1..] {
                let content = el.inner_html();
                let mut section = Section {
                    text: plain(&content),
                    html: content,
                };
                if let Some(quoted) = el
                    .child_elements()
                    .find(|c| c.value().name() == "blockquote")
                {
                    let header = el
                        .child_elements()
                        .next()
                        .map(|h| plain(&h.inner_html()))
                        .unwrap_or_default();
                    section.text = format!(
                        "{header}\n{}",
                        plain(&quoted.inner_html())
                            .split('\n')
                            .map(|l| format!("> {l}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    );
                }
                if el.attr("data-inlark-signature").is_some() {
                    doc.signature = section
                } else if el.attr("data-inlark-quote").is_some() {
                    doc.quote = section
                } else {
                    return Self::source(html);
                }
            }
            return doc;
        }
        if html.is_empty() {
            return Self {
                body: Body {
                    text: s(draft, "text").to_string(),
                    ..Default::default()
                },
                ..Default::default()
            };
        }
        let mut document = Self::source(html);
        // Existing Electron/Tiptap drafts use ordinary paragraphs, inline marks and lists.
        // Keep unrepresentable imported layouts editable as HTML instead of flattening them.
        let supported = sections.iter().all(|block| {
            if block.attr("data-inlark-signature").is_some()
                || block.attr("data-inlark-signature-text").is_some()
            {
                return true;
            }
            if !matches!(block.value().name(), "p" | "ul") {
                return false;
            }
            block.descendants().filter_map(ElementRef::wrap).all(|e| {
                let tag = e.value().name();
                matches!(
                    tag,
                    "p" | "ul" | "li" | "br" | "strong" | "b" | "em" | "i" | "a"
                ) && e
                    .value()
                    .attrs()
                    .all(|(k, _)| tag == "a" && matches!(k, "href" | "target" | "rel" | "class"))
            })
        }) && !sections.is_empty()
            && root
                .children()
                .all(|n| n.value().as_text().is_none_or(|t| t.text.trim().is_empty()));
        if supported {
            let mut chunks = String::new();
            for block in sections {
                if block.attr("data-inlark-signature").is_some()
                    || block.attr("data-inlark-signature-text").is_some()
                {
                    let html = block.inner_html();
                    document.signature = Section {
                        text: plain(&html).trim_start_matches('\n').to_string(),
                        html,
                    };
                } else {
                    chunks.push_str(&block.html())
                }
            }
            document.body = authored_body(Html::parse_fragment(&chunks).root_element());
            document.source = None;
        }
        let text = draft["text"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| plain(html));
        document.original = Some((html.to_owned(), text));
        document
    }
    fn source(html: &str) -> Self {
        Self {
            source: Some(html.into()),
            ..Default::default()
        }
    }
    pub fn editor_text(&self) -> String {
        self.source.as_ref().unwrap_or(&self.body.text).clone()
    }
    pub fn snapshot(&self) -> (String, String) {
        if let Some(original) = &self.original {
            return original.clone();
        }
        if let Some(html) = &self.source {
            return (html.clone(), plain(html));
        }
        let mut html = format!("<div data-inlark-body=\"\">{}</div>", self.body.html(false));
        for (key, section) in [("signature", &self.signature), ("quote", &self.quote)] {
            if !section.html.is_empty() {
                html.push_str(&format!(
                    "<div data-inlark-{key}=\"\">{}</div>",
                    section.html
                ))
            }
        }
        let text = [&self.body.text, &self.signature.text, &self.quote.text]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n\n");
        (html, text)
    }
    pub fn preview(&self) -> String {
        if let Some(html) = &self.source {
            return parse_body(html).html(true);
        }
        let mut html = self.body.html(true);
        for section in [&self.signature, &self.quote] {
            if !section.html.is_empty() {
                html.push_str("<p>");
                html.push_str(&parse_body(&section.html).html(true));
                html.push_str("</p>")
            }
        }
        html
    }
    pub fn set_signature(&mut self, settings: &Value, identity: &Value) {
        self.original = None;
        let key = json!([identity["accountId"], identity["id"]]).to_string();
        let (html, value) = if let Some(own) = settings["signatures"][&key].as_str() {
            (settings["htmlSignatures"][&key] == true, own)
        } else if !s(identity, "htmlSignature").trim().is_empty() {
            (true, s(identity, "htmlSignature"))
        } else {
            (false, s(identity, "textSignature"))
        };
        self.signature = if html {
            Section {
                html: value.into(),
                text: plain(value),
            }
        } else {
            Section {
                html: lines(value),
                text: value.into(),
            }
        };
        if let Some(source) = &mut self.source {
            let dom = Html::parse_fragment(source);
            let root = dom.root_element();
            let marked = root.child_elements().find(|e| {
                e.attr("data-inlark-signature").is_some()
                    || e.attr("data-inlark-signature-text").is_some()
            });
            let replacement = if self.signature.html.is_empty() {
                String::new()
            } else {
                format!(
                    "<div data-inlark-signature=\"\">{}</div>",
                    self.signature.html
                )
            };
            if let Some(block) = marked {
                *source = root.inner_html().replacen(&block.html(), &replacement, 1);
            } else {
                source.push_str(&replacement)
            }
            self.signature = Section::default();
        }
    }
}

pub fn addresses(values: &[Value]) -> String {
    values
        .iter()
        .map(|a| {
            let name = s(a, "name");
            if name.is_empty() {
                s(a, "email").to_string()
            } else {
                format!(
                    "\"{}\" <{}>",
                    name.replace('\\', "\\\\").replace('"', "\\\""),
                    s(a, "email")
                )
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn parse_addresses(input: &str) -> Vec<Value> {
    let (mut quote, mut escaped, mut angle, mut start) = (false, false, false, 0);
    let mut out = Vec::new();
    let mut add = |token: &str| {
        let t = token.trim();
        if t.is_empty() {
            return;
        }
        let (name, email) = t
            .strip_suffix('>')
            .and_then(|v| v.rsplit_once('<'))
            .unwrap_or(("", t));
        let name = name.trim();
        let name = name
            .strip_prefix('"')
            .and_then(|n| n.strip_suffix('"'))
            .unwrap_or(name)
            .replace("\\\"", "\"")
            .replace("\\\\", "\\");
        out.push(json!({"name":name,"email":email.trim()}));
    };
    for (pos, c) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if quote && c == '\\' {
            escaped = true;
            continue;
        }
        if c == '"' {
            quote = !quote
        }
        if !quote {
            match c {
                '<' => angle = true,
                '>' => angle = false,
                ',' | ';' | '\n' if !angle => {
                    add(&input[start..pos]);
                    start = pos + c.len_utf8()
                }
                _ => {}
            }
        }
    }
    add(&input[start..]);
    out
}
pub fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !email
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "<>,;\"".contains(c))
}

pub fn seed_reply(
    draft: &mut Value,
    doc: &mut Document,
    mode: &str,
    msg: &Value,
    identities: &[Value],
) -> Option<Value> {
    let by_recipient = |field: &str| {
        identities.iter().find(|i| {
            array(msg, field)
                .iter()
                .any(|a| s(a, "email").eq_ignore_ascii_case(s(i, "email")))
        })
    };
    let identity = by_recipient("to")
        .or_else(|| by_recipient("cc"))
        .or(identities.first())
        .cloned();
    let forward = mode == "forward";
    let subject = s(msg, "subject");
    let prefix = if forward {
        "Fwd: "
    } else if subject.to_ascii_lowercase().starts_with("re:") {
        ""
    } else {
        "Re: "
    };
    draft["subject"] = json!(format!("{prefix}{subject}"));
    let from = addresses(array(msg, "from"));
    let date = s(msg, "receivedAt");
    let body = msg["text"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| plain(s(msg, "html")));
    let header = if forward {
        let mut h = format!(
            "---------- Forwarded message ----------\nFrom: {from}\nDate: {date}\nSubject: {subject}\nTo: {}",
            addresses(array(msg, "to"))
        );
        if !array(msg, "cc").is_empty() {
            h.push_str(&format!("\nCc: {}", addresses(array(msg, "cc"))))
        }
        h
    } else {
        format!("On {date}, {from} wrote:")
    };
    doc.quote = Section {
        text: format!(
            "{header}\n{}",
            if forward {
                body.clone()
            } else {
                body.split('\n')
                    .map(|l| format!("> {l}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        ),
        html: if forward {
            format!("<p>{}</p><p>{}</p>", lines(&header), lines(&body))
        } else {
            format!(
                "<p>{}</p><blockquote>{}</blockquote>",
                lines(&header),
                lines(&body)
            )
        },
    };
    if !forward {
        let mut seen: std::collections::HashSet<String> = identities
            .iter()
            .map(|i| s(i, "email").to_lowercase())
            .collect();
        let mut unique = |a: &&Value| seen.insert(s(a, "email").to_lowercase());
        let reply_to = array(msg, "replyTo");
        let mut to: Vec<_> = if reply_to.is_empty() {
            array(msg, "from")
        } else {
            reply_to
        }
        .iter()
        .filter(&mut unique)
        .cloned()
        .collect();
        if to.is_empty() {
            to = array(msg, "to")
                .iter()
                .filter(&mut unique)
                .cloned()
                .collect()
        }
        draft["to"] = json!(to);
        if mode == "replyAll" {
            draft["cc"] = json!(
                array(msg, "to")
                    .iter()
                    .chain(array(msg, "cc"))
                    .filter(&mut unique)
                    .collect::<Vec<_>>()
            )
        }
        if !msg["threadId"].is_null() {
            draft["replyThreadId"] = msg["threadId"].clone()
        }
        if msg["messageId"].is_array() {
            draft["inReplyTo"] = msg["messageId"].clone()
        }
        draft["references"] = json!(
            array(msg, "references")
                .iter()
                .chain(array(msg, "messageId"))
                .collect::<Vec<_>>()
        );
    }
    if msg["security"]["encrypted"] == true || msg["encryptionIntent"] == true {
        draft["encryption"] = json!("encrypt");
        draft["encryptionRequired"] = json!(true);
    }
    identity
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn styled_unicode_and_lists_round_trip_after_edits() {
        let mut d = Document::default();
        d.body.edit("Hi 🪶!\n\n• café\n• tea\n".into());
        let start = d.body.text.find("café").unwrap();
        d.body.toggle(start..start + "café".len(), Style::Bold);
        d.body.edit(d.body.text.replacen("Hi", "Bonjour", 1));
        let (html, text) = d.snapshot();
        assert!(html.contains("<li><strong>café</strong></li>"));
        assert!(html.contains("<ul>"));
        let restored = Document::resume(&json!({"html":html,"text":text}));
        assert_eq!(restored.snapshot(), (html, text));
    }
    #[test]
    fn quoted_recipient_names_survive_reopening() {
        let a = json!([{"name":"Doe, Sam","email":"sam@example.org"},{"name":"Maker \"A\"","email":"a@example.org"}]);
        assert_eq!(
            parse_addresses(&addresses(a.as_array().unwrap())),
            *a.as_array().unwrap()
        );
        assert_eq!(parse_addresses("a@example.org; b@example.org").len(), 2);
    }
    #[test]
    fn reply_all_uses_alias_and_excludes_own_and_blind_addresses() {
        let add = |email: &str| json!({"name":"","email":email});
        let ids = json!([{"id":"main","email":"me@example.org"},{"id":"alias","email":"alias@example.org"}]);
        let msg = json!({"subject":"Re: report","replyTo":[add("reply@example.org")],"from":[add("sender@example.org")],
           "to":[add("ALIAS@example.org"),add("other@example.org")],"cc":[add("OTHER@example.org"),add("cc@example.org")],
           "bcc":[add("hidden@example.org")],"messageId":["mid"],"references":["parent"],"threadId":"thread",
           "security":{"encrypted":true},"text":"private body"});
        let mut d = json!({"bcc":[]});
        let mut doc = Document::default();
        let identity =
            seed_reply(&mut d, &mut doc, "replyAll", &msg, ids.as_array().unwrap()).unwrap();
        assert_eq!(identity["id"], "alias");
        assert_eq!(d["to"], json!([add("reply@example.org")]));
        assert_eq!(
            d["cc"],
            json!([add("other@example.org"), add("cc@example.org")])
        );
        assert_eq!(d["bcc"], json!([]));
        assert_eq!(d["subject"], "Re: report");
        assert_eq!(d["references"], json!(["parent", "mid"]));
        assert_eq!(d["replyThreadId"], "thread");
        assert_eq!(d["inReplyTo"], json!(["mid"]));
        assert_eq!(d["encryptionRequired"], true);
        assert_eq!(d["encryption"], "encrypt");
        let (html, text) = doc.snapshot();
        assert_eq!(Document::resume(&json!({"html":html})).snapshot().1, text);
    }
    #[test]
    fn forwarding_does_not_inherit_recipients_or_thread() {
        let mut doc = Document::default();
        let mut d = json!({"to":[],"cc":[],"bcc":[]});
        seed_reply(
            &mut d,
            &mut doc,
            "forward",
            &json!({"subject":"Hi","to":[{"email":"a@example.org"}],"threadId":"thread","messageId":["mid"],"html":"<p>First</p><p>Second</p>"}),
            &[],
        );
        assert!(d.get("inReplyTo").is_none());
        assert!(d.get("replyThreadId").is_none());
        assert_eq!(d["to"], json!([]));
        assert!(doc.quote.text.ends_with("First\nSecond"));
        assert_eq!(d["subject"], "Fwd: Hi");
    }
    #[test]
    fn imported_html_survives_and_preview_loads_no_external_resources() {
        let html = "<table><tr><td>Keep me</td></tr></table><img src='https://example.org/pixel'><script>bad()</script>";
        let doc = Document::resume(&json!({"html":html}));
        let (out, text) = doc.snapshot();
        assert_eq!(out, html);
        assert_eq!(text, "Keep me");
        assert!(!doc.preview().contains("https://"));
        assert!(!doc.preview().contains("bad()"));
        assert!(!safe_link("javascript:alert(1)"));
    }
    #[test]
    fn replacing_signature_preserves_authored_content_and_uses_settings() {
        let mut doc = Document::default();
        doc.body.edit("Ship it".into());
        let i = json!({"id":"alias","accountId":"account","htmlSignature":"<b>Server</b>"});
        doc.set_signature(&json!({}), &i);
        assert_eq!(doc.signature.text, "Server");
        let settings = json!({"signatures":{"[\"account\",\"alias\"]":"Regards\nSam"}});
        doc.set_signature(&settings, &i);
        let (html, text) = doc.snapshot();
        assert_eq!(text, "Ship it\n\nRegards\nSam");
        assert!(!html.contains("Server"));
    }
}
