use quick_xml::{Reader, XmlVersion, escape::resolve_xml_entity, events::Event};

use super::{MAX_BYTES, Security, Server, normalize_host};

pub(super) struct Config {
    pub incoming: Server,
    pub outgoing: Server,
    pub provider: Option<String>,
}

pub(super) fn parse(xml: &str, email: &str) -> Option<Config> {
    let root = parse_xml(xml)?;
    if root.name != "clientConfig" {
        return None;
    }

    let provider = root.child("emailProvider")?;
    let (local, domain) = email.rsplit_once('@')?;
    let domain = domain.to_lowercase();
    let substitute = |value: &str| {
        value
            .replace("%EMAILADDRESS%", email)
            .replace("%EMAILLOCALPART%", local)
            .replace("%EMAILDOMAIN%", &domain)
    };
    let preferred = |tag: &str, kind: &str| {
        provider
            .children
            .iter()
            .filter(|child| {
                child.name == tag
                    && child
                        .kind
                        .as_deref()
                        .is_some_and(|value| value.eq_ignore_ascii_case(kind))
            })
            .filter_map(|element| parse_server(element, email, &substitute))
            // min_by_key returns the first matching server when priorities are equal.
            .min_by_key(|server| server.security != Security::Tls)
    };
    let display_name = ["displayName", "displayShortName"]
        .into_iter()
        .map(|name| provider.text(name))
        .find(|name| !name.is_empty())
        .map(|name| truncate_utf16(&name.split_whitespace().collect::<Vec<_>>().join(" "), 100));
    Some(Config {
        incoming: preferred("incomingServer", "imap")?,
        outgoing: preferred("outgoingServer", "smtp")?,
        provider: display_name,
    })
}

fn truncate_utf16(value: &str, limit: usize) -> String {
    let mut remaining = limit;
    value
        .chars()
        .take_while(|character| {
            let Some(next) = remaining.checked_sub(character.len_utf16()) else {
                return false;
            };
            remaining = next;
            true
        })
        .collect()
}

fn parse_server(
    element: &Element,
    email: &str,
    substitute: impl Fn(&str) -> String,
) -> Option<Server> {
    let security = match element.text("socketType").to_ascii_uppercase().as_str() {
        "SSL" => Security::Tls,
        "STARTTLS" => Security::StartTls,
        _ => return None,
    };
    let mut auth = element
        .children
        .iter()
        .filter(|child| child.name == "authentication")
        .peekable();
    if auth.peek().is_some()
        && !auth.any(|child| {
            matches!(
                child.text.trim().to_ascii_lowercase().as_str(),
                "password-cleartext" | "password-encrypted" | "plain" | "secure"
            )
        })
    {
        return None;
    }
    let port = element.text("port");
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let host = normalize_host(&substitute(element.text("hostname")));
    let username = substitute(element.text("username"));
    let username = if username.is_empty() {
        email
    } else {
        &username
    };
    let server = Server::new(host, port.parse().ok()?, security, username);
    server.valid().then_some(server)
}

struct Element {
    name: String,
    kind: Option<String>,
    text: String,
    children: Vec<Element>,
}

impl Element {
    fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|child| child.name == name)
    }

    fn text(&self, name: &str) -> &str {
        self.child(name).map_or("", |child| child.text.trim())
    }
}

// Keep the same bounded XML subset as the desktop parser. No DTDs, custom entities, or PIs.
fn parse_xml(xml: &str) -> Option<Element> {
    if xml.len() > MAX_BYTES {
        return None;
    }
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    reader.config_mut().check_comments = true;
    let mut stack = Vec::<Element>::new();
    let mut root = None;
    let mut element_count = 0;
    let mut allow_declaration = true;
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                if root.is_some() || stack.len() >= 32 || element_count == 4096 {
                    return None;
                }
                allow_declaration = false;
                element_count += 1;
                let qualified = tag.name();
                let name = std::str::from_utf8(qualified.as_ref()).ok()?;
                if !name.split(':').all(valid_name_part) || name.matches(':').count() > 1 {
                    return None;
                }
                let mut kind = None;
                for attribute in tag.attributes() {
                    let attribute = attribute.ok()?;
                    let name = std::str::from_utf8(attribute.key.as_ref()).ok()?;
                    if !name.split(':').all(valid_name_part) || attribute.value.contains(&b'<') {
                        return None;
                    }
                    let value = attribute
                        .decoded_and_normalized_value_with(
                            XmlVersion::Implicit1_0,
                            reader.decoder(),
                            1,
                            resolve_xml_entity,
                        )
                        .ok()?;
                    if name == "type" {
                        kind = Some(value.into_owned());
                    }
                }
                stack.push(Element {
                    name: name.into(),
                    kind,
                    text: String::new(),
                    children: Vec::new(),
                });
            }
            Event::End(_) => {
                let element = stack.pop()?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(element);
                } else {
                    root = Some(element);
                }
            }
            Event::Text(text) => {
                let text = text.decode().ok()?;
                if let Some(parent) = stack.last_mut() {
                    parent.text.push_str(&text);
                } else if !text.trim().is_empty() {
                    return None;
                }
            }
            Event::CData(text) => stack.last_mut()?.text.push_str(&text.decode().ok()?),
            Event::GeneralRef(reference) => {
                let text = &mut stack.last_mut()?.text;
                if let Some(character) = reference.resolve_char_ref().ok()? {
                    text.push(character);
                } else {
                    text.push_str(resolve_xml_entity(&reference.decode().ok()?)?);
                }
            }
            Event::Decl(declaration) if allow_declaration => {
                declaration.version().ok()?;
                allow_declaration = false;
            }
            Event::Comment(_) => allow_declaration = false,
            Event::Eof => return if stack.is_empty() { root } else { None },
            _ => return None,
        }
    }
}

fn valid_name_part(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}
