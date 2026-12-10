// Ported from apps/desktop/src/main/auth-detection.ts, which adapts AuthFill (GPL-3.0).
// AuthFill contributors, apps/extension/src/utils/detection.ts at 7462d616bc781f07945d5ea87345c316ef2583fa.
// https://github.com/authfill/authfill/blob/7462d616bc781f07945d5ea87345c316ef2583fa/apps/extension/src/utils/detection.ts
// Modified for native inlark on 2026-12-10 with bounded local HTML parsing and explicit rejection
// of protected messages. See apps/desktop/resources/THIRD_PARTY_NOTICES.md
// and apps/desktop/resources/authfill-GPL-3.0.txt. inlark is distributed under AGPL-3.0.

use regex::{Regex, RegexSet};
use scraper::{ElementRef, Html};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::LazyLock};
use url::Url;

const MAX_BODY: usize = 200_000;
const MAX_SUBJECT: usize = 1_000;
const MAX_LINK: usize = 8_192;
const MIN_SCORE: u16 = 60;
const MIN_LEAD: u16 = 15;
const PGP_ARMOR: [&str; 2] = [
    "-----BEGIN PGP MESSAGE-----",
    "-----BEGIN PGP SIGNED MESSAGE-----",
];

#[derive(Default)]
pub(crate) struct AuthInput<'a> {
    pub(crate) subject: &'a str,
    pub(crate) text: &'a str,
    pub(crate) html: &'a str,
    /// A preview can end inside a candidate.
    pub(crate) partial: bool,
    /// Set from the source envelope, including when a protected message has been decrypted.
    pub(crate) protected: bool,
}

/// Checks the current preference before background clipboard handling.
pub(crate) fn auto_copy_enabled(settings: &Value) -> bool {
    settings["autoCopyAuth"].as_bool() == Some(true)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Code,
    Link,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    ResetPassword,
    Verify,
    VerifyEmail,
    SignIn,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::ResetPassword => "resetPassword",
            Self::Verify => "verify",
            Self::VerifyEmail => "verifyEmail",
            Self::SignIn => "signIn",
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Evidence {
    score: u16,
    action: Option<Action>,
}

type Candidates = HashMap<(Kind, String), Evidence>;

fn remember(candidates: &mut Candidates, kind: Kind, value: &str, evidence: Evidence) {
    let best = candidates.entry((kind, value.to_owned())).or_default();
    if evidence.score > best.score {
        *best = evidence;
    }
}

/// Returns a single high-confidence code or link for the local UI. Parsing performs no I/O.
pub(crate) fn detect_auth(input: AuthInput<'_>) -> Option<Value> {
    if input.protected
        || PGP_ARMOR
            .iter()
            .any(|marker| input.text.contains(marker) || input.html.contains(marker))
    {
        return None;
    }

    let candidates = extract_candidates(input);
    let mut ranked = candidates
        .iter()
        .filter(|(_, evidence)| evidence.score >= MIN_SCORE);
    let mut best = ranked.next()?;
    let mut second_score = 0;
    for candidate in ranked {
        if candidate.1.score > best.1.score {
            second_score = best.1.score;
            best = candidate;
        } else {
            second_score = second_score.max(candidate.1.score);
        }
    }
    let ((kind, value), evidence) = best;
    if evidence.score - second_score < MIN_LEAD {
        return None;
    }
    let mut result =
        json!({"type": if *kind == Kind::Code { "code" } else { "link" }, "value": value});
    if let Some(action) = evidence.action {
        result["action"] = json!(action.name());
    }
    Some(result)
}

fn extract_candidates(input: AuthInput<'_>) -> Candidates {
    let mut candidates = Candidates::new();
    let heading = prefix(input.subject, MAX_SUBJECT);
    let heading_clipped = heading.len() != input.subject.len();
    let heading = normalize_spaces(heading);
    let html = prefix(input.html, MAX_BODY);
    let html_text = html_to_text(html);
    if PGP_ARMOR.iter().any(|marker| html_text.contains(marker)) {
        return candidates;
    }
    for (body, clipped) in [
        (input.text, false),
        (&html_text, html.len() != input.html.len()),
    ] {
        let bounded = prefix(body, MAX_BODY);
        let content = unquoted(bounded);
        let combined = format!("{heading}\n\n{}", normalize_spaces(&content));
        let text_end = if (input.partial || clipped || bounded.len() != body.len())
            && !content.trim().is_empty()
        {
            trimmed_end(&combined)
        } else {
            usize::MAX
        };
        let subject_end = if heading_clipped {
            trimmed_end(&heading)
        } else {
            usize::MAX
        };
        let complete_value = |start: usize, end: usize| {
            end < text_end && (start >= heading.len() || end < subject_end)
        };

        let mut without_links = String::with_capacity(combined.len());
        let mut last_end = 0;
        for found in PATTERNS.link.find_iter(&combined) {
            // Preserve offsets so context windows and excerpt checks still refer to the original text.
            without_links.push_str(&combined[last_end..found.start()]);
            without_links.extend(std::iter::repeat_n(' ', found.len()));
            last_end = found.end();
            if complete_value(found.start(), found.end()) {
                extract_link(
                    &combined,
                    found.start(),
                    found.as_str(),
                    &heading,
                    &mut candidates,
                );
            }
        }
        without_links.push_str(&combined[last_end..]);
        extract_codes(
            &combined,
            &without_links,
            &heading,
            complete_value,
            &mut candidates,
        );
    }
    candidates
}

fn extract_link(body: &str, index: usize, raw: &str, heading: &str, candidates: &mut Candidates) {
    let link = raw.trim_end_matches(['.', ',', ';', ':', ')', ']', '}']);
    if prefix(link, MAX_LINK).len() != link.len() || link.chars().any(char::is_control) {
        return;
    }
    let Ok(url) = Url::parse(link) else { return };
    if !url.username().is_empty() || url.password().is_some() {
        return;
    }
    let path_and_query = &url[url::Position::BeforePath..url::Position::AfterQuery];
    let target = &url[url::Position::BeforePath..];
    if (url.path() == "/"
        && url.query().is_none_or(str::is_empty)
        && url.fragment().is_none_or(str::is_empty))
        || PATTERNS.file_extension.is_match(url.path())
        || PATTERNS.footer.is_match(path_and_query)
    {
        return;
    }

    // Hostnames contribute no authentication evidence.
    let before = &body[before_units(body, index, 100)..index];
    let context = PATTERNS.context.matches(before).iter().count() as u16;
    let target_context = PATTERNS.target_context.is_match(target);
    if !target_context && context == 0 {
        return;
    }
    let mut score = 20 + 2 * keyword_score(target) + 15 * context;
    if target_context {
        score += 30;
    }
    if context > 0 {
        score += 20;
    }
    let action = link_action(
        &body[before_units(body, index, 300)..index],
        target,
        heading,
    );
    remember(candidates, Kind::Link, link, Evidence { score, action });
}

fn link_action(before: &str, target: &str, heading: &str) -> Option<Action> {
    let label = before
        .rsplit('\n')
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let label = &label[before_units(label, label.len(), 120)..];
    for (source, is_target) in [
        (label, false),
        (target, true),
        (before, false),
        (heading, false),
    ] {
        for (action, text_pattern, target_pattern) in &PATTERNS.actions {
            if (if is_target {
                target_pattern
            } else {
                text_pattern
            })
            .is_match(source)
            {
                return Some(
                    if *action == Action::Verify && !is_target && PATTERNS.email.is_match(source) {
                        Action::VerifyEmail
                    } else {
                        *action
                    },
                );
            }
        }
    }
    None
}

fn extract_codes(
    body: &str,
    without_links: &str,
    heading: &str,
    complete_value: impl Fn(usize, usize) -> bool,
    candidates: &mut Candidates,
) {
    let mut cursor = 0;
    while let Some(groups) = PATTERNS.code.captures_at(without_links, cursor) {
        let found = groups.get(1).expect("code group is always present");
        let index = found.start();
        cursor = found.end();
        if index > 0 && code_neighbor(without_links.as_bytes()[index - 1]) {
            cursor = index + 1;
            continue;
        }
        let raw = match trim_prose(found.as_str()) {
            Ok(raw) if raw.len() == found.len() || PATTERNS.whole_code.is_match(raw) => raw,
            Ok(_) => continue,
            Err(restart) => {
                cursor = index + restart;
                continue;
            }
        };
        let end = index + raw.len();
        if !complete_value(index, end) {
            continue;
        }
        let before = &without_links[before_units(body, index, 80)..index];
        let line_before = before.rsplit('\n').next().unwrap_or_default();
        let after = &without_links[end..after_units(body, end, 40)];
        let labeled = PATTERNS.code_label.is_match(before);
        let own_line = line_before.trim().is_empty() && PATTERNS.line_end.is_match(after);
        let inline_subject = index < heading.len() && PATTERNS.context.is_match(heading);
        let context_phrases = PATTERNS.context.matches(before).iter().count() as u16;
        if !(labeled || own_line && context_phrases > 0 || inline_subject) {
            continue;
        }

        let value: String = raw.chars().filter(char::is_ascii_alphanumeric).collect();
        let has_digit = value.bytes().any(|byte| byte.is_ascii_digit());
        let labeled_caps =
            labeled && value.len() <= 10 && value.bytes().all(|byte| byte.is_ascii_uppercase());
        if !(has_digit || labeled_caps)
            || PATTERNS.unrelated.is_match(before)
            || !labeled && PATTERNS.year.is_match(&value)
            || PATTERNS.date_or_ip.is_match(raw)
            || PATTERNS.time_prefix.is_match(before)
            || PATTERNS.time_suffix.is_match(after)
            || PATTERNS.phone_prefix.is_match(line_before)
            || PATTERNS.phone_suffix.is_match(after)
        {
            continue;
        }
        let context = &without_links[before_units(body, index, 200)..after_units(body, end, 80)];
        let length_score = match value.len() {
            6 => 15,
            0..=8 => 12,
            _ => 10,
        };
        let mut score = 20 + length_score + keyword_score(context) + 25 * context_phrases;
        if labeled {
            score += 30;
        }
        if inline_subject {
            score += 25;
        }
        remember(
            candidates,
            Kind::Code,
            &value,
            Evidence {
                score,
                action: None,
            },
        );
    }
}

fn code_neighbor(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'@' | b'/')
}

/// A space or a period followed by space can introduce prose adjacent to a code.
/// A leading word returns the byte offset where scanning should resume.
fn trim_prose(raw: &str) -> Result<&str, usize> {
    let mut start = 0;
    let mut previous = None;
    for separator in PATTERNS.separator.find_iter(raw) {
        let nearby = previous.unwrap_or(separator);
        if is_prose(&raw[start..separator.start()], nearby.as_str()) {
            return if start == 0 {
                Err(separator.end())
            } else {
                Ok(&raw[..nearby.start()])
            };
        }
        previous = Some(separator);
        start = separator.end();
    }
    if let Some(separator) = previous
        && is_prose(&raw[start..], separator.as_str())
    {
        return Ok(&raw[..separator.start()]);
    }
    Ok(raw)
}

fn is_prose(group: &str, separator: &str) -> bool {
    group.bytes().all(|byte| byte.is_ascii_alphabetic())
        && group.bytes().any(|byte| byte.is_ascii_lowercase())
        && separator.bytes().any(|byte| byte.is_ascii_whitespace())
        && separator
            .bytes()
            .all(|byte| byte.is_ascii_whitespace() || byte == b'.')
}

fn keyword_score(text: &str) -> u16 {
    PATTERNS
        .keywords
        .matches(text)
        .iter()
        .map(|index| KEYWORDS[index].1)
        .sum()
}

fn unquoted(body: &str) -> String {
    let mut result = String::with_capacity(body.len());
    for line in body.split_inclusive('\n') {
        if PATTERNS.reply.is_match(line.trim_end()) {
            break;
        }
        if line.trim_start_matches([' ', '\t']).starts_with('>') {
            if line.ends_with('\n') {
                result.push('\n');
            }
        } else {
            result.push_str(line);
        }
    }
    result
}

fn normalize_spaces(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains(['\u{a0}', '\u{202f}']) {
        text.replace(['\u{a0}', '\u{202f}'], " ").into()
    } else {
        text.into()
    }
}

fn trimmed_end(text: &str) -> usize {
    text.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '…'))
        .len()
}

// The desktop limits and context windows are measured in UTF-16 units. Map them to
// UTF-8 byte boundaries for the Rust parser and regex matches.
fn before_units(text: &str, end: usize, limit: usize) -> usize {
    let mut remaining = limit;
    for (index, ch) in text[..end].char_indices().rev() {
        let units = ch.len_utf16();
        if units > remaining {
            return index + ch.len_utf8();
        }
        remaining -= units;
    }
    0
}

fn after_units(text: &str, start: usize, limit: usize) -> usize {
    let mut remaining = limit;
    for (offset, ch) in text[start..].char_indices() {
        let units = ch.len_utf16();
        if units > remaining {
            return start + offset;
        }
        remaining -= units;
    }
    text.len()
}

fn prefix(text: &str, limit: usize) -> &str {
    // ASCII and many short fields cannot exceed the limit in UTF-16 when within it in bytes.
    if text.len() <= limit {
        text
    } else {
        &text[..after_units(text, 0, limit)]
    }
}

#[derive(Default)]
struct HtmlText {
    text: String,
    line_breaks: usize,
    space: bool,
}

impl HtmlText {
    fn text(&mut self, value: &str, uppercase: bool, preformatted: bool) {
        for ch in value.chars() {
            if !preformatted && matches!(ch, ' ' | '\t' | '\r' | '\n' | '\x0c' | '\u{200b}') {
                self.space = true;
                continue;
            }
            if !self.text.is_empty() {
                if self.line_breaks > 0 {
                    self.text
                        .extend(std::iter::repeat_n('\n', self.line_breaks));
                } else if self.space {
                    self.text.push(' ');
                }
            }
            self.line_breaks = 0;
            self.space = false;
            if uppercase {
                self.text.extend(ch.to_uppercase());
            } else {
                self.text.push(ch);
            }
        }
    }

    fn block(&mut self, line_breaks: usize) {
        self.line_breaks = self.line_breaks.max(line_breaks);
        if line_breaks > 0 {
            self.space = false;
        }
    }
}

fn html_to_text(html: &str) -> String {
    if html.is_empty() {
        return String::new();
    }
    let document = Html::parse_fragment(html);
    let mut output = HtmlText::default();
    visit_html(document.root_element(), &mut output, false, false, 0);
    output.text
}

fn visit_html(
    element: ElementRef<'_>,
    output: &mut HtmlText,
    uppercase: bool,
    preformatted: bool,
    depth: usize,
) {
    // Bound stack use for malformed or unusually deeply nested mail.
    let tag = element.value().name();
    if depth > 128
        || matches!(
            tag,
            "blockquote" | "img" | "script" | "style" | "head" | "title" | "template"
        )
        || element
            .value()
            .classes()
            .any(|class| class == "gmail_quote")
    {
        return;
    }
    if tag == "br" {
        output.line_breaks += 1;
        output.space = false;
        return;
    }
    let (leading, trailing) = match tag {
        "h1" | "h2" | "h3" => (3, 2),
        "h4" | "h5" | "h6" | "p" | "pre" | "ul" | "ol" | "hr" => (2, 2),
        "article" | "aside" | "div" | "footer" | "form" | "header" | "li" | "main" | "nav"
        | "section" => (1, 1),
        _ => (0, 0),
    };
    output.block(leading);
    if tag == "li" {
        // A value on a separate list item is not on its own line. Keep the marker
        // nonnumeric so an ordered list's numbering cannot become a code.
        output.text("* ", false, false);
    }
    let uppercase = uppercase || matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
    let preformatted = preformatted || tag == "pre";
    let start = output.text.len();
    for child in element.children() {
        if let Some(text) = child.value().as_text() {
            output.text(&text.text, uppercase, preformatted);
        } else if let Some(element) = ElementRef::wrap(child) {
            visit_html(element, output, uppercase, preformatted, depth + 1);
        }
    }
    // Keep web targets and their label text. For other targets, keep the inline boundary
    // without giving the detector any tokens from the attribute.
    if tag == "a"
        && let Some(href) = element.attr("href").map(str::trim)
        && !href.is_empty()
        && !href.starts_with('#')
        && output.text[start..].trim() != href
    {
        let has_label = !output.text[start..].trim().is_empty();
        let web = href
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
            || href
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case("http://"));
        if web || has_label {
            output.space |= has_label;
            output.text(if web { href } else { "[]" }, false, preformatted);
        }
    }
    if tag == "hr" {
        output.text(
            "----------------------------------------",
            false,
            preformatted,
        );
    }
    output.block(trailing);
}

const CODE_GROUPS: &[&[usize]] = &[
    &[5, 5, 5, 5],
    &[4, 4, 4, 4],
    &[5, 5, 5],
    &[3, 3, 3, 3],
    &[7, 7],
    &[4, 4, 4],
    &[6, 6],
    &[1, 1, 1, 1, 1, 1, 1],
    &[3, 3, 3],
    &[1, 1, 1, 1, 1, 1],
    &[5, 5],
    &[10],
    &[1, 1, 1, 1, 1],
    &[4, 4],
    &[9],
    &[8],
    &[2, 2, 2],
    &[7],
    &[3, 3],
    &[1, 1, 1, 1],
    &[6],
    &[5],
    &[4],
];
const SEPARATOR: &str = r"[ \t]{0,3}[-*_ .][ \t]{0,3}";

const KEYWORDS: &[(&str, u16)] = &[
    (r"\bverif(?:y|ies|ied|ying|ication)\b", 12),
    (r"\bconfirm(?:s?|ed|ing|ation)\b", 8),
    (r"\bactivat(?:e|es|ed|ing|ion)\b", 8),
    (r"\bauthenticat(?:e|es|ed|ing|ion)\b", 12),
    (r"\bsecurit(?:y|ies)\b", 12),
    (r"\blog[-\s]?in\b|\bsign[-\s]?in\b", 8),
    (r"\botp\b|\b2fa\b|\btwo[-\s]?(?:step|factor)\b", 12),
    (r"\bone[-\s]?time\b|\bpin\b|\bpass[-\s]?code\b", 8),
    (r"\bpassword\b|\bcode\b|\btoken\b", 8),
    (r"\bmagic[-\s_]?link\b", 12),
    (
        r"\b(?:bestätig|bestaetig|verifizier|sicherheits|anmelde|einmal)[a-zäöüß]*\b",
        12,
    ),
    (r"\bpasswort\b|\bzurücksetzen\b|\bzuruecksetzen\b", 8),
];

const CONTEXT_PHRASES: &[&str] = &[
    r"(?:verify|confirm)\s+your\s+(?:email|account)",
    r"(?:click|tap)\s+(?:here\s+)?to\s+(?:verify|confirm|sign\s*in|log\s*in)",
    r"activate\s+your\s+account|email\s+verification|complete\s+your\s+registration",
    r"reset\s+(?:your\s+)?password|password\s+reset|forgot\s+your\s+password",
    r"your\s+(?:\w+\s+){0,2}code\s+is|enter\s+(?:the|this|your)\s+code|use\s+this\s+code",
    r"(?:verification|security|authentication|login|sign[- ]?in|one[- ]?time|reset|confirmation)\s+(?:code|link)",
    r"\bmagic[- ]link\b|\bsign[- ]?in\b|\blog[- ]?in\b",
    r"(?:bestätigungs|bestaetigungs|verifizierungs|sicherheits|anmelde|einmal)(?:code|link)",
    r"(?:dein|ihr)(?:e|en)?\s+(?:code|passwort)|passwort\s+zur(?:ü|ue)cksetzen",
    r"(?:e-?mail|konto)\s+bestätigen|bestätigen\s+sie\s+(?:ihre|die)\s+e-?mail",
];

const LINK_ACTIONS: [(Action, &str, &str); 3] = [
    (
        Action::ResetPassword,
        r"\b(?:reset|recover|change)\s+(?:your\s+|my\s+|the\s+)?password\b|\b(?:choose|create|set)\s+(?:up\s+)?(?:a\s+)?new\s+password\b|\bpassword\s+(?:reset|recovery)\b|\bforgot(?:ten)?\s+(?:your\s+)?password\b|passwort\s+(?:zur(?:ü|ue)cksetzen|(?:ä|ae)ndern|vergessen|festlegen)|neues\s+passwort",
        r"(?:^|[/#?&=_.-])(?:reset|reset-?password|password|passwort|recover|recovery)(?:[/#?&=_.-]|$)",
    ),
    (
        Action::Verify,
        r"\bverif(?:y|ies|ication)\b|\bconfirm(?:ation)?\b|\bactivat(?:e|ion)\b|\bvalidate\b|complete\s+(?:your\s+)?registration|best(?:ä|ae)tig|verifizier|aktivier",
        r"(?:^|[/#?&=_.-])(?:verify|verification|confirm|confirmation|activate|activation|validate|bestaetigen|bestätigen)(?:[/#?&=_.-]|$)",
    ),
    (
        Action::SignIn,
        r"\bmagic[\s-]?link\b|\bsign[\s-]?in\b|\blog[\s-]?in\b|\banmelde(?:n|link)\b|\beinloggen\b",
        r"(?:^|[/#?&=_.-])(?:login|log-in|signin|sign-in|sign_in|magic|magic-?link|magiclink)(?:[/#?&=_.-]|$)",
    ),
];

struct Patterns {
    actions: [(Action, Regex, Regex); 3],
    keywords: RegexSet,
    context: RegexSet,
    code: Regex,
    whole_code: Regex,
    separator: Regex,
    code_label: Regex,
    unrelated: Regex,
    reply: Regex,
    link: Regex,
    file_extension: Regex,
    footer: Regex,
    target_context: Regex,
    email: Regex,
    line_end: Regex,
    year: Regex,
    date_or_ip: Regex,
    time_prefix: Regex,
    time_suffix: Regex,
    phone_prefix: Regex,
    phone_suffix: Regex,
}

// JavaScript's word boundaries and \w are ASCII, even when surrounding text is Unicode.
fn accept_js_boundaries(pattern: &str) -> String {
    pattern
        .replace(r"\b", r"(?-u:\b)")
        .replace(r"\w", r"[A-Za-z0-9_]")
}

fn regex(pattern: &str) -> Regex {
    Regex::new(&accept_js_boundaries(pattern)).expect("valid authentication expression")
}

fn case_insensitive(pattern: &str) -> Regex {
    regex(&format!("(?i){pattern}"))
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| {
    let code_body = CODE_GROUPS
        .iter()
        .map(|groups| {
            groups
                .iter()
                .map(|size| format!("[A-Za-z0-9]{{{size}}}"))
                .collect::<Vec<_>>()
                .join(SEPARATOR)
        })
        .collect::<Vec<_>>()
        .join("|");
    let set = |patterns: &[&str]| {
        RegexSet::new(
            patterns
                .iter()
                .map(|pattern| format!("(?i){}", accept_js_boundaries(pattern))),
        )
        .expect("valid authentication expression set")
    };
    Patterns {
        actions: LINK_ACTIONS.map(|(action, text, target)| {
            (action, case_insensitive(text), case_insensitive(target))
        }),
        keywords: set(&KEYWORDS
            .iter()
            .map(|(pattern, _)| *pattern)
            .collect::<Vec<_>>()),
        context: set(CONTEXT_PHRASES),
        // Consume a right delimiter outside the captured value, then resume at the value's end.
        // This lets grouped alternatives backtrack at the same boundaries as the desktop regex.
        code: regex(&format!(r"({code_body})(?:[^A-Za-z0-9@/]|$)")),
        whole_code: regex(&format!("^(?:{code_body})$")),
        separator: regex(SEPARATOR),
        code_label: case_insensitive(
            r"(?:\b(?:code|otp|pin|passcode|token)|(?:bestätigungs|bestaetigungs|verifizierungs|sicherheits|anmelde|einmal)code)\s*(?:(?:is|ist|lautet)\s*)?[:=\-]?\s*$",
        ),
        unrelated: case_insensitive(
            r"\b(?:order|invoice|phone|tel|zip|postal|tracking|ticket|reference|discount|promo|coupon|voucher|gift|product|booking|reservation|bestellung|rechnung|telefon|postleitzahl|gutschein|rabatt|aktionscode|buchung|ip|date|datum|time|zeit|expires?\s+in|valid\s+for|g[üu]ltig)\b[^\n:]{0,25}:?\s*$",
        ),
        reply: case_insensitive(
            r"^(?:On .+wrote:|Am .+schrieb .+:|[- ]*Original Message[- ]*|[- ]*Forwarded message[- ]*)$",
        ),
        link: case_insensitive(r#"https?://[^\s<>"']+"#),
        file_extension: case_insensitive(r"\.(?:png|jpe?g|gif|svg|webp|pdf|zip|css|js|ico)$"),
        footer: case_insensitive(
            r"(?:unsubscribe|opt[-_]?out|privacy|terms|support|help)(?:[/?#=&_-]|$)",
        ),
        target_context: case_insensitive(
            r"(?:^|[/#?&=_-])(?:verify|verification|confirm|confirmation|activate|activation|auth|authenticate|magic|reset|login|signin|sign[-_]in|bestätigen|bestaetigen)(?:[/#?&=_-]|$)",
        ),
        email: case_insensitive(r"\be-?mail\b|\b(?:email\s+)?address\b|\badresse\b"),
        line_end: regex(r"^\s*(?:\n|$)"),
        year: regex(r"^(?:19|20)[0-9]{2}$"),
        date_or_ip: regex(
            r"^(?:[0-9]{4}[-.][0-9]{2}[-.][0-9]{2}|[0-9]{2}[-.][0-9]{2}[-.][0-9]{4}|[0-9]{1,3}(?:\.[0-9]{1,3}){3})$",
        ),
        time_prefix: regex(r"[0-9]:$"),
        time_suffix: regex(r"^:[0-9]"),
        phone_prefix: regex(r"[+0-9][0-9 ().-]{2,}$"),
        phone_suffix: regex(r"^[ .-]*[0-9]"),
    }
});

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Option<Value> {
        detect_auth(AuthInput {
            text,
            ..AuthInput::default()
        })
    }

    fn html(html: &str) -> Option<Value> {
        detect_auth(AuthInput {
            html,
            ..AuthInput::default()
        })
    }

    #[test]
    fn copies_normalized_codes_without_adjacent_prose() {
        for (text, value) in [
            ("Your verification code is: 012345", "012345"),
            ("Your password reset code: 008821", "008821"),
            ("Your verification code:\n123 456", "123456"),
            ("Your verification code: ABC-123", "ABC123"),
            ("Your verification code: AB12-CD34", "AB12CD34"),
            ("Your verification code: 0-1-2-3-4-5", "012345"),
            ("Your code is: ABCDEF", "ABCDEF"),
            ("Your security code 4829", "4829"),
            ("Ihr Bestätigungscode lautet: 012345", "012345"),
            ("Dein Anmeldecode ist: 001234", "001234"),
            ("Passwort zurücksetzen\nIhr Code: 089123", "089123"),
            ("Your verification code: 123\u{a0}456", "123456"),
            ("Your verification code: 123\u{202f}456", "123456"),
            (
                "Your verification code is 731904. Thanks for signing up.",
                "731904",
            ),
            (
                "Your verification code is 731904 Thanks for signing up",
                "731904",
            ),
            ("Your verification code: 123 456 Thanks", "123456"),
            ("Your verification code is abcd - 1234.", "abcd1234"),
            ("Your verification code is 1234 * abcd.", "1234abcd"),
            (
                "https://[broken\nYour verification code is: 012345",
                "012345",
            ),
        ] {
            assert_eq!(
                plain(text),
                Some(json!({"type":"code", "value":value})),
                "{text}"
            );
        }
    }

    #[test]
    fn recognizes_link_actions_with_the_closest_evidence() {
        for (label, action) in [
            ("Reset your password", Some("resetPassword")),
            (
                "Forgot your password? Choose a new one",
                Some("resetPassword"),
            ),
            ("Passwort zurücksetzen", Some("resetPassword")),
            ("Click the link below to sign in", Some("signIn")),
            ("Your magic link", Some("signIn")),
            ("Dein Anmeldelink", Some("signIn")),
            ("Verify your email address", Some("verifyEmail")),
            ("Bestätigen Sie Ihre E-Mail-Adresse", Some("verifyEmail")),
            ("Confirm your sign-in from a new device", Some("verify")),
            ("Activate your account", Some("verify")),
            ("Your security link", None),
        ] {
            let url = "https://example.test/e?token=sample";
            let result = plain(&format!("{label}: {url}")).unwrap_or_else(|| panic!("{label}"));
            assert_eq!(result["type"], "link", "{label}");
            assert_eq!(result["value"], url, "{label}");
            assert_eq!(
                result.get("action").and_then(Value::as_str),
                action,
                "{label}"
            );
        }
        assert_eq!(html(r#"<p>Please confirm your email.</p><a href="https://example.test/e?token=sample">Sign in to Example</a>"#).unwrap()["action"], "signIn");
        assert_eq!(html(r#"<p>Use this link to continue your login.</p><a href="https://example.test/password/reset?token=sample">Continue</a>"#).unwrap()["action"], "resetPassword");
        assert_eq!(detect_auth(AuthInput {
            subject: "Reset your password",
            text: "Your requested link to proceed (security): https://example.test/e?token=sample",
            ..AuthInput::default()
        }).unwrap()["action"], "resetPassword");
    }

    #[test]
    fn keeps_html_entities_and_mime_alternatives() {
        assert_eq!(
            html(
                r#"<script>Your code is: 999999</script><img src="https://example.test/login/1234"><p>Your verification code:</p><strong>012&#51;45</strong>"#
            ),
            Some(json!({"type":"code","value":"012345"}))
        );
        assert_eq!(
            html(
                r#"<a href="https://example.test/?token=sample&amp;user=1">Reset your password</a>"#
            ),
            Some(
                json!({"type":"link","value":"https://example.test/?token=sample&user=1","action":"resetPassword"})
            )
        );
        for html in ["<p>Your code is: 123456</p>", "<p>View in browser</p>"] {
            let source = AuthInput {
                text: "Your code is: 123 456",
                html,
                ..AuthInput::default()
            };
            assert_eq!(extract_candidates(source).len(), 1);
        }
    }

    #[test]
    fn list_markers_keep_adjacent_items_apart() {
        assert!(html("<ul><li>Your verification code:</li><li>123456</li></ul>").is_none());
        assert!(
            html(r#"<ol start="123456"><li>Use this sign-in code:</li><li>Continue</li></ol>"#)
                .is_none()
        );
        assert_eq!(
            html("<ol><li>Your verification code: 123456</li></ol>").unwrap()["value"],
            "123456"
        );
    }

    #[test]
    fn declines_unrelated_or_unsafe_values() {
        for text in [
            "Your order number: 123456",
            "Your discount code is: SUMMER24",
            "Your promo code is: 123456",
            "Dein Gutschein Code ist: 123456",
            "Verify your order\nOrder: 123456",
            "Security update\nPhone: 123 456 7890",
            "Security update\nIP: 192.168.100.100",
            "Your verification code expires at 12:3456",
            "Your code expires on 2026-10-24",
            "Your code expires on 24.10.2026",
            "Security update\n2026",
            "Your verification code expires in 1234 seconds",
            "Verify your email\nAccount",
            "Read our security policy: https://example.test/privacy",
            "Verify your email at https://example.test/",
            "Your order: https://example.test/orders/123456",
            "Your order: https://example.test/?token=abcdef",
            "Read the OAuth documentation: https://example.test/oauth/docs",
            "Verify your email: https://user:pass@example.test/verify?token=sample",
            "Verify your email: https://example.test/unsubscribe?token=sample",
            "Verify your email: https://example.test/image.png?token=sample",
            "Your order: https://security.example.test/?token=abcdef",
        ] {
            assert_eq!(plain(text), None, "{text}");
        }
        assert!(
            html(r#"<p>Verify your account</p><a href="javascript:987654">123456</a>"#).is_none()
        );
    }

    #[test]
    fn declines_competitors_and_does_not_accumulate_duplicates() {
        let text = "Your verification code: 123456";
        let value = (Kind::Code, "123456".to_owned());
        let single = extract_candidates(AuthInput {
            text,
            ..AuthInput::default()
        });
        let repeated = format!("{text}\n").repeat(100);
        let many = extract_candidates(AuthInput {
            text: &repeated,
            ..AuthInput::default()
        });
        assert_eq!(single[&value].score, many[&value].score);
        assert!(plain("Your verification code: 123456\nYour verification code: 654321").is_none());
        assert!(
            plain(
                "Sign in: https://example.test/login/aaaa\nSign in: https://example.test/login/bbbb"
            )
            .is_none()
        );
        assert!(
            detect_auth(AuthInput {
                text,
                html: "<div>Your verification code: 654321</div>",
                ..AuthInput::default()
            })
            .is_none()
        );
    }

    #[test]
    fn ignores_quoted_and_protected_content() {
        for text in [
            "Thanks\n> Your verification code: 012345",
            "Thanks\n  > Your verification code: 012345",
            "Thanks\nOn Tuesday someone wrote:\nYour verification code: 012345",
            "Thanks\r\nAm Montag schrieb Example:\r\nYour verification code: 012345",
            "-----Original Message-----\nYour verification code: 012345",
            "Thanks\n---------- Forwarded message ---------\nYour verification code: 012345",
        ] {
            assert!(plain(text).is_none(), "{text}");
        }
        assert!(
            html("<p>Thanks</p><blockquote>Your verification code: 012345</blockquote>").is_none()
        );
        assert!(
            html(r#"<p>Thanks</p><div class="gmail_quote">Your verification code: 012345</div>"#)
                .is_none()
        );
        for (text, html, protected) in [
            ("-----BEGIN PGP MESSAGE-----\nabc", "", false),
            ("", "<pre>-----BEGIN PGP MESSAGE-----\nabc</pre>", false),
            ("", "<pre>&#45;----BEGIN PGP MESSAGE-----\nabc</pre>", false),
            ("-----BEGIN PGP SIGNED MESSAGE-----\nabc", "", false),
            ("Your verification code: 482913", "", true),
        ] {
            assert!(
                detect_auth(AuthInput {
                    subject: "Your verification code: 482913",
                    text,
                    html,
                    protected,
                    partial: false
                })
                .is_none()
            );
        }
    }

    #[test]
    fn distinguishes_complete_values_from_truncated_excerpts() {
        for text in [
            "Your verification code is 4829",
            "Your verification code is 4829…",
            "Your verification code is 4829...",
            "Verify your email: https://example.test/verify?token=ab",
        ] {
            assert!(
                detect_auth(AuthInput {
                    text,
                    partial: true,
                    ..AuthInput::default()
                })
                .is_none(),
                "{text}"
            );
        }
        for (subject, text, value) in [
            (
                "813718 is your verification code",
                "Enter this code to finish signing in. It expires in",
                "813718",
            ),
            (
                "Sign in to Example",
                "Your verification code is 482913. It expires in 10 minutes. If you didn’t",
                "482913",
            ),
            ("Your verification code: 482913", "", "482913"),
        ] {
            assert_eq!(
                detect_auth(AuthInput {
                    subject,
                    text,
                    partial: true,
                    ..AuthInput::default()
                })
                .unwrap()["value"],
                value
            );
        }
        assert_eq!(
            plain("Your verification code is 482913").unwrap()["value"],
            "482913"
        );

        let code = "Your verification code: ";
        let text = format!("{}\n{code}482913", " ".repeat(MAX_BODY - code.len() - 5));
        assert!(plain(&text).is_none());
        let subject = format!("{} {code}482913", " ".repeat(MAX_SUBJECT - code.len() - 5));
        assert!(
            detect_auth(AuthInput {
                subject: &subject,
                ..AuthInput::default()
            })
            .is_none()
        );
    }

    #[test]
    fn automatic_copy_requires_boolean_true() {
        for value in [
            json!({}),
            json!({"autoCopyAuth":null}),
            json!({"autoCopyAuth":false}),
            json!({"autoCopyAuth":"true"}),
        ] {
            assert!(!auto_copy_enabled(&value));
        }
        assert!(auto_copy_enabled(&json!({"autoCopyAuth":true})));
    }
}
