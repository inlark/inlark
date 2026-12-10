//! Build a passive, bounded HTML document. The only image URLs reaching Blitz
//! are indices into a per-message map populated by the host.
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, states::RawKind,
};
use std::cell::RefCell;
use url::Url;

const MAX_HTML: usize = 2 * 1024 * 1024;
const MAX_TAGS: usize = 6000;
const MAX_DEPTH: usize = 64;
pub const MAX_IMAGES: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ImageSource {
    ContentId(String),
    Remote(String),
    Embedded(String),
}

#[derive(Default)]
pub struct Prepared {
    pub(crate) body: String,
    pub text: String,
    pub images: Vec<ImageSource>,
    pub links: Vec<String>,
    pub designed: bool,
}

#[derive(Default)]
struct Builder {
    result: Prepared,
    stack: Vec<String>,
    hidden_raw: Option<String>,
    suppressed: Option<(String, usize)>,
    text_only: bool,
    oversized: bool,
    tags: usize,
    table_work: usize,
    table_depth: usize,
}

pub fn safe_link(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() > 4096
        || value.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    let url = Url::parse(value).ok()?;
    match url.scheme() {
        "http" | "https"
            if url.has_host() && url.username().is_empty() && url.password().is_none() =>
        {
            Some(url.into())
        }
        "mailto"
            if !url.path().is_empty()
                && !value.to_ascii_lowercase().contains("%0d")
                && !value.to_ascii_lowercase().contains("%0a") =>
        {
            Some(url.into())
        }
        _ => None,
    }
}

fn image_source(value: &str) -> Option<ImageSource> {
    let value = value.trim();
    let (scheme, rest) = value.split_once(':')?;
    if scheme.eq_ignore_ascii_case("cid") && !rest.is_empty() && rest.len() <= 998 {
        return Some(ImageSource::ContentId(
            rest.trim_matches(['<', '>']).to_owned(),
        ));
    }
    if scheme.eq_ignore_ascii_case("data") && rest.starts_with("image/") {
        return Some(ImageSource::Embedded(value.to_owned()));
    }
    safe_link(value)
        .filter(|s| s.starts_with("http"))
        .map(ImageSource::Remote)
}

pub fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn allowed_tag(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "abbr"
            | "address"
            | "article"
            | "aside"
            | "b"
            | "bdi"
            | "bdo"
            | "big"
            | "blockquote"
            | "br"
            | "caption"
            | "center"
            | "cite"
            | "code"
            | "col"
            | "colgroup"
            | "dd"
            | "del"
            | "div"
            | "dl"
            | "dt"
            | "em"
            | "figure"
            | "figcaption"
            | "font"
            | "footer"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "i"
            | "img"
            | "ins"
            | "kbd"
            | "li"
            | "main"
            | "mark"
            | "ol"
            | "p"
            | "pre"
            | "s"
            | "samp"
            | "section"
            | "small"
            | "span"
            | "strike"
            | "strong"
            | "sub"
            | "sup"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "tt"
            | "u"
            | "ul"
            | "wbr"
    )
}

fn block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "blockquote"
            | "br"
            | "dd"
            | "div"
            | "dt"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "hr"
            | "li"
            | "p"
            | "pre"
            | "section"
            | "tr"
    )
}

fn attr<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|a| &*a.name.local == name)
        .map(|a| a.value.as_ref())
}

fn declarations(style: &str) -> impl Iterator<Item = (&str, &str)> {
    style.split(';').filter_map(|declaration| {
        let (key, value) = declaration.split_once(':')?;
        let value = match value.split_once('!') {
            Some((v, priority)) if priority.trim().eq_ignore_ascii_case("important") => v,
            _ => value,
        };
        Some((key.trim(), value.trim()))
    })
}

fn tiny_dimension(value: &str) -> bool {
    let v = value.trim().to_ascii_lowercase();
    v.strip_suffix("px")
        .unwrap_or(&v)
        .parse::<f32>()
        .is_ok_and(|n| (0.0..=1.0).contains(&n))
}

fn attribute(out: &mut String, key: &str, value: &str) {
    out.push(' ');
    out.push_str(key);
    out.push_str("=\"");
    out.push_str(&escape_text(value));
    out.push('"');
}

// Permit a small set of bounded paint/length functions. CSS escapes, comments,
// resource functions, repeat counts and arbitrary selector syntax stay out.
fn allowed_css_value(value: &str) -> bool {
    if value.len() > 256
        || !value
            .chars()
            .all(|c| c.is_alphanumeric() || " #.,%/-+'\"()!".contains(c))
        || value.contains("/*")
    {
        return false;
    }
    let bytes = value.as_bytes();
    let mut at = 0;
    let mut depth = 0_u8;
    while at < bytes.len() {
        let c = bytes[at];
        if c == b'#' {
            at += 1;
            while at < bytes.len() && bytes[at].is_ascii_hexdigit() {
                at += 1;
            }
            continue;
        }
        if c.is_ascii_digit() || c == b'.' {
            let start = at;
            at += 1;
            while at < bytes.len() && (bytes[at].is_ascii_digit() || bytes[at] == b'.') {
                at += 1;
            }
            if value[start..at].parse::<f32>().is_ok_and(|n| n > 8192.) {
                return false;
            }
            if bytes.get(at).is_some_and(|c| c.eq_ignore_ascii_case(&b'e'))
                && bytes
                    .get(at + 1)
                    .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-'))
            {
                return false;
            }
            continue;
        }
        if c == b'(' {
            if depth >= 3 {
                return false;
            }
            let mut start = at;
            while start > 0 && (bytes[start - 1].is_ascii_alphabetic() || bytes[start - 1] == b'-')
            {
                start -= 1;
            }
            let func = value[start..at].to_ascii_lowercase();
            if !matches!(
                func.as_str(),
                "rgb"
                    | "rgba"
                    | "hsl"
                    | "hsla"
                    | "linear-gradient"
                    | "radial-gradient"
                    | "calc"
                    | "min"
                    | "max"
                    | "clamp"
            ) {
                return false;
            }
            // Restrict math to additive lengths. Division by near-zero lengths
            // can turn tiny authored dimensions into unbounded surfaces.
            if matches!(func.as_str(), "calc" | "min" | "max" | "clamp") && value.contains('/') {
                return false;
            }
            depth += 1;
        } else if c == b')' {
            let Some(d) = depth.checked_sub(1) else {
                return false;
            };
            depth = d;
        }
        at += 1;
    }
    depth == 0
}

// Email clients use inline presentation. Reject resource references and
// active or unbounded layout features, keeping ordinary mail CSS intact.
fn inline_style(style: &str) -> String {
    if style.len() > 8192 {
        return String::new();
    }
    let mut out = String::new();
    for declaration in style.split(';') {
        let Some((key, value)) = declaration.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if !allowed_css_value(value) {
            continue;
        }
        let allowed = matches!(
            key.as_str(),
            "background"
                | "background-color"
                | "background-image"
                | "background-repeat"
                | "background-position"
                | "background-size"
                | "color"
                | "width"
                | "height"
                | "min-width"
                | "min-height"
                | "max-width"
                | "max-height"
                | "margin"
                | "padding"
                | "border"
                | "border-radius"
                | "border-width"
                | "border-style"
                | "border-color"
                | "border-spacing"
                | "border-collapse"
                | "box-sizing"
                | "table-layout"
                | "display"
                | "float"
                | "clear"
                | "font"
                | "font-family"
                | "font-size"
                | "font-weight"
                | "font-style"
                | "line-height"
                | "letter-spacing"
                | "vertical-align"
                | "text-align"
                | "text-decoration"
                | "text-decoration-line"
                | "text-decoration-style"
                | "text-decoration-thickness"
                | "text-underline-offset"
                | "text-indent"
                | "text-decoration-color"
                | "text-transform"
                | "white-space"
                | "word-break"
                | "overflow-wrap"
                | "list-style-type"
                | "direction"
                | "visibility"
                | "align-items"
                | "justify-content"
                | "flex-direction"
                | "flex"
                | "flex-grow"
                | "flex-shrink"
                | "flex-basis"
                | "flex-wrap"
                | "gap"
        ) || ["margin-", "padding-", "border-"].iter().any(|p| {
            key.strip_prefix(p)
                .is_some_and(|s| matches!(s, "top" | "bottom" | "left" | "right"))
        });
        if !allowed {
            continue;
        }
        if key == "display"
            && !matches!(
                value.trim_end_matches("!important").trim(),
                "none"
                    | "block"
                    | "inline"
                    | "inline-block"
                    | "flex"
                    | "inline-flex"
                    | "table"
                    | "inline-table"
                    | "table-row"
                    | "table-cell"
                    | "table-row-group"
            )
        {
            continue;
        }
        out.push_str(&key);
        out.push(':');
        out.push_str(value);
        out.push(';');
    }
    out
}

impl Builder {
    fn newline(&mut self) {
        if !self.result.text.ends_with('\n') {
            self.result.text.push('\n');
        }
    }

    fn close_to(&mut self, pos: usize) {
        while self.stack.len() > pos {
            let tag = self.stack.pop().unwrap();
            if tag == "table" {
                self.table_depth -= 1;
            }
            self.result.body.push_str("</");
            self.result.body.push_str(&tag);
            self.result.body.push('>');
        }
    }

    fn tag(&mut self, tag: Tag) -> TokenSinkResult<()> {
        let name = tag.name.as_ref();
        if let Some(hidden) = &self.hidden_raw {
            if tag.kind == TagKind::EndTag && name == hidden {
                self.hidden_raw = None;
            }
            return TokenSinkResult::Continue;
        }
        if tag.kind == TagKind::StartTag
            && matches!(
                name,
                "script" | "style" | "title" | "iframe" | "textarea" | "noscript" | "xmp"
            )
        {
            self.hidden_raw = Some(name.to_owned());
            return TokenSinkResult::RawData(if name == "script" {
                RawKind::ScriptData
            } else {
                RawKind::Rawtext
            });
        }
        if let Some((root, depth)) = &mut self.suppressed {
            if name == root {
                if tag.kind == TagKind::EndTag {
                    *depth -= 1;
                    if *depth == 0 {
                        self.suppressed = None;
                    }
                } else {
                    *depth += 1;
                }
            }
            return TokenSinkResult::Continue;
        }
        let hidden = tag.kind == TagKind::StartTag
            && (matches!(
                name,
                "template" | "svg" | "math" | "object" | "video" | "audio" | "select"
            ) || attr(&tag, "hidden").is_some()
                || attr(&tag, "style").is_some_and(|s| {
                    declarations(s).any(|(key, value)| {
                        (key.eq_ignore_ascii_case("display") && value.eq_ignore_ascii_case("none"))
                            || (key.eq_ignore_ascii_case("visibility")
                                && value.eq_ignore_ascii_case("hidden"))
                            || (key.eq_ignore_ascii_case("opacity")
                                && value.parse::<f32>() == Ok(0.0))
                    })
                }));
        if hidden {
            if !matches!(
                name,
                "area"
                    | "base"
                    | "br"
                    | "col"
                    | "embed"
                    | "hr"
                    | "img"
                    | "input"
                    | "link"
                    | "meta"
                    | "param"
                    | "source"
                    | "track"
                    | "wbr"
            ) && !(tag.self_closing && matches!(name, "svg" | "math"))
            {
                self.suppressed = Some((name.to_owned(), 1));
            }
            return TokenSinkResult::Continue;
        }
        if !allowed_tag(name) {
            return TokenSinkResult::Continue;
        }
        if block(name) {
            self.newline();
        }
        if self.text_only {
            if name == "img"
                && let Some(alt) = attr(&tag, "alt")
            {
                self.result.text.push_str(alt);
            }
            return TokenSinkResult::Continue;
        }
        if tag.kind == TagKind::EndTag {
            if let Some(pos) = self.stack.iter().rposition(|s| s == name) {
                self.close_to(pos);
            }
            return TokenSinkResult::Continue;
        }
        self.tags += 1;
        if self.tags > MAX_TAGS || self.stack.len() >= MAX_DEPTH || self.table_depth >= 10 {
            self.oversized = true;
            return TokenSinkResult::Continue;
        }
        if name == "table" {
            self.table_depth += 1;
            self.result.designed |= self.table_depth > 1;
        }
        if matches!(name, "td" | "th") {
            let span = |k| {
                attr(&tag, k)
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 64)
            };
            self.table_work += span("colspan") * span("rowspan");
            if self.table_work > 16_384 {
                self.oversized = true;
                return TokenSinkResult::Continue;
            }
        }
        let style = attr(&tag, "style").map(inline_style).unwrap_or_default();
        let mut src = None;
        if name == "img" {
            let pixel = |key| {
                attr(&tag, key).is_some_and(tiny_dimension)
                    || declarations(&style)
                        .any(|(k, v)| k.eq_ignore_ascii_case(key) && tiny_dimension(v))
            };
            if pixel("width") && pixel("height") {
                return TokenSinkResult::Continue;
            }
            if self.result.images.len() < MAX_IMAGES {
                if let Some(image) = attr(&tag, "src").and_then(image_source) {
                    let i = self
                        .result
                        .images
                        .iter()
                        .position(|v| v == &image)
                        .unwrap_or_else(|| {
                            self.result.images.push(image);
                            self.result.images.len() - 1
                        });
                    src = Some(format!("inlark-image://message/{i}"));
                }
            }
            if let Some(alt) = attr(&tag, "alt") {
                self.result.text.push_str(alt);
            }
            self.result.designed = true;
        }
        self.result.designed |= attr(&tag, "bgcolor").is_some() || style.contains("background");
        let out = &mut self.result.body;
        out.push('<');
        out.push_str(name);
        if let Some(src) = src {
            attribute(out, "src", &src);
        }
        if !style.is_empty() {
            attribute(out, "style", &style);
        }
        if name == "a" && self.result.links.len() < 128 {
            if let Some(link) = attr(&tag, "href").and_then(safe_link) {
                self.result.links.push(link.clone());
                attribute(out, "href", &link);
            }
        }
        for a in &tag.attrs {
            let key = a.name.local.as_ref();
            let value = a.value.as_ref().trim();
            if value.len() > 512 {
                continue;
            }
            let keep = match key {
                "alt" | "align" | "valign" | "bgcolor" | "color" | "dir" | "lang" | "face"
                | "hidden" => true,
                "width" | "height" | "cellpadding" | "cellspacing" | "border" | "size" => value
                    .trim_end_matches('%')
                    .parse::<u32>()
                    .is_ok_and(|v| v <= 8192),
                "colspan" | "rowspan" | "span" => {
                    value.parse::<u32>().is_ok_and(|v| (1..=64).contains(&v))
                }
                _ => false,
            };
            if keep {
                attribute(out, key, value);
            }
        }
        out.push('>');
        if !matches!(name, "br" | "img" | "hr" | "wbr" | "col") {
            self.stack.push(name.to_owned());
        }
        TokenSinkResult::Continue
    }
}

struct Sink(RefCell<Builder>);
impl TokenSink for Sink {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut b = self.0.borrow_mut();
        if b.oversized {
            return TokenSinkResult::Continue;
        }
        match token {
            Token::TagToken(tag) => return b.tag(tag),
            Token::CharacterTokens(text) if b.hidden_raw.is_none() && b.suppressed.is_none() => {
                if !b.text_only {
                    b.result.body.push_str(&escape_text(&text));
                }
                b.result.text.push_str(&text);
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn tokenize(html: &str, text_only: bool) -> Builder {
    let builder = Builder {
        text_only,
        ..Default::default()
    };
    let tokenizer = Tokenizer::new(Sink(RefCell::new(builder)), Default::default());
    let input = BufferQueue::default();
    input.push_back(html.into());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.0.into_inner()
}

/// Extract a bounded readable excerpt when the HTML-only part exceeds the
/// layout budget. This path does not construct or lay out a DOM.
pub fn text_excerpt(html: &str) -> String {
    tokenize(&html[..html.floor_char_boundary(MAX_HTML)], true)
        .result
        .text
        .trim()
        .to_owned()
}

pub fn prepare(html: &str) -> Result<Prepared, &'static str> {
    if html.len() > MAX_HTML {
        return Err("Message exceeds the HTML size limit.");
    }
    let mut b = tokenize(html, false);
    if b.oversized {
        return Err("Message exceeds the HTML layout limit.");
    }
    b.close_to(0);
    b.result.text = b.result.text.trim().to_owned();
    if b.result.text.is_empty() && b.result.images.is_empty() {
        return Err("No readable HTML body.");
    }
    Ok(b.result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inherited_hidden_content_never_offers_image_requests() {
        let html = "<div hidden><p><img src='https://images.example.test/banner'></p></div><svg><a href='https://example.test/svg'>icon</a></svg><div style='DISPLAY: none !IMPORTANT'><img src='https://images.example.test/preheader'></div><img style='width:1px!important;height:1.0PX' src='https://images.example.test/pixel'><p>Visible content</p>";
        let p = prepare(html).unwrap();
        assert!(p.images.is_empty() && p.links.is_empty());
        assert_eq!(p.text, "Visible content");
    }

    #[test]
    fn oversized_html_only_mail_keeps_a_safe_text_excerpt() {
        let html = format!(
            "{}Hi &amp; welcome<script>ignored</script><img alt='Leaf' src='file:///leaf'>",
            "<div>".repeat(100)
        );
        assert!(prepare(&html).is_err());
        assert_eq!(text_excerpt(&html), "Hi & welcomeLeaf");
    }
}
