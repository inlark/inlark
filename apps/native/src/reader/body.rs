use crate::{
    theme::{Skin, skin},
    ui::{Client, button},
};
use gpui::{prelude::*, *};
use gpui_component::text::TextView;
use inlark_mail_render::{self as mail, Appearance, ImageSource, Images, Prepared, RasterAsset};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Layout {
    width: u32,
    scale: u32,
    zoom: u16,
    colors: Appearance,
    revision: usize,
}

struct Texture {
    tiles: Vec<(Arc<RenderImage>, f32)>,
    links: Vec<mail::LinkRegion>,
    height: f32,
    zoom: f32,
}

impl Texture {
    fn new(frame: mail::Rendered, layout: Layout) -> Self {
        let zoom = f32::from(layout.zoom) / 100.;
        let display_scale = frame.width as f32 / layout.width as f32;
        // GPUI uses BGRA. Keep individual textures small enough for platform
        // atlas limits, including on high DPI displays and tall newsletters.
        let stride = frame.width as usize * 4;
        let mut tiles = Vec::new();
        for tile in frame.rgba.chunks(stride * 1024) {
            let height = (tile.len() / stride) as u32;
            let mut bgra = tile.to_vec();
            for pixel in bgra.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            let image =
                image::RgbaImage::from_raw(frame.width, height, bgra).expect("complete RGBA rows");
            let tile = RenderImage::new([image::Frame::new(image)]);
            tiles.push((Arc::new(tile), height as f32 / display_scale));
        }
        Self {
            tiles,
            links: frame.links,
            zoom,
            height: frame.height as f32 / display_scale,
        }
    }

    fn release(self, window: &mut Window, cx: &mut App) {
        for (image, _) in self.tiles {
            cx.drop_image(image, Some(window));
        }
    }
}

pub(super) struct OpenMailto(pub String);

impl EventEmitter<OpenMailto> for Body {}

enum Auth {
    Code(String),
    Link(String),
}

impl Auth {
    fn from_message(message: &Value) -> Option<Self> {
        let candidate = &message["authCandidate"];
        let value = candidate["value"].as_str()?;
        match candidate["type"].as_str()? {
            "code"
                if !value.is_empty()
                    && value.len() <= 128
                    && !value.chars().any(char::is_control) =>
            {
                Some(Self::Code(value.to_owned()))
            }
            "link" => mail::safe_link(value)
                .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
                .map(Self::Link),
            _ => None,
        }
    }

    fn value(&self) -> &str {
        match self {
            Self::Code(code) | Self::Link(code) => code,
        }
    }
}

pub(super) struct Body {
    client: Client,
    message: Arc<Value>,
    prepared: Option<Arc<Prepared>>,
    plain: SharedString,
    selection_html: SharedString,
    loading: bool,
    text_mode: bool,
    pub(super) reader_colors: bool,
    pub(super) preview_only: bool,
    zoom: u16,
    desired: Option<Layout>,
    completed: Option<Layout>,
    painting: bool,
    texture: Option<Texture>,
    error: Option<&'static str>,
    images: Images,
    image_revision: usize,
    requested: HashSet<usize>,
    pending: VecDeque<usize>,
    fetching: bool,
    unavailable: usize,
    allow_remote: bool,
    consent: bool,
    hint: Option<&'static str>,
    auth_copied: bool,
}

impl Body {
    pub(super) fn new(
        client: Client,
        message: Arc<Value>,
        allow_remote: bool,
        reader_colors: bool,
        zoom: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let raw = message.clone();
        let task = cx.background_executor().spawn(async move {
            let source = raw["html"].as_str().filter(|s| !s.trim().is_empty());
            let text = raw["text"].as_str().filter(|s| !s.trim().is_empty());
            // A provider can return the same plain text as both MIME parts.
            let looks_like_html = |s: &str| {
                s.contains("</") || {
                    let lower = s[..s.floor_char_boundary(2048)].to_ascii_lowercase();
                    lower.contains("<img ")
                        || lower.contains("<!doctype html")
                        || lower.contains("<hr")
                }
            };
            let (prepared, error) = match source.filter(|s| Some(*s) != text || looks_like_html(s))
            {
                Some(html) => match mail::prepare(html) {
                    Ok(body) => (Some(body), None),
                    Err(error) => (None, Some(error)),
                },
                None => (None, None),
            };
            let excerpt = source
                .filter(|_| text.is_none() && error.is_some())
                .map(mail::text_excerpt);
            let visible = prepared
                .as_ref()
                .map(|b| b.text.as_str())
                .filter(|s| !s.is_empty())
                .or(text)
                .or(excerpt.as_deref().filter(|s| !s.is_empty()))
                .or_else(|| raw["preview"].as_str().filter(|s| !s.is_empty()))
                .unwrap_or("No readable message body.");
            // Bound the text component's layout work for very large messages.
            let limit = visible.floor_char_boundary(256 * 1024);
            let clipped = limit < visible.len();
            let plain: SharedString = visible[..limit].to_owned().into();
            let html: SharedString =
                format!("<p>{}</p>", mail::escape_text(&plain).replace('\n', "<br>")).into();
            let prepared = if clipped || error.is_some() {
                None
            } else {
                prepared.or_else(|| mail::prepare(&plain_body_html(&plain)).ok())
            };
            (
                prepared.map(Arc::new),
                plain,
                html,
                error.or(clipped.then_some("Showing the first 256 KiB of this message.")),
            )
        });
        cx.spawn(async move |entity, cx| {
            let (body, text, html, error) = task.await;
            let _ = entity.update(cx, |view, cx| {
                view.loading = false;
                view.prepared = body;
                view.plain = text;
                view.selection_html = html;
                view.error = error;
                view.enqueue_images(cx);
                cx.notify();
            });
        })
        .detach();
        cx.on_release_in(window, |view, window, cx| {
            if let Some(texture) = view.texture.take() {
                texture.release(window, cx);
            }
        })
        .detach();
        Self {
            client,
            message,
            prepared: None,
            plain: "".into(),
            selection_html: "".into(),
            loading: true,
            text_mode: false,
            preview_only: false,
            reader_colors,
            zoom,
            desired: None,
            completed: None,
            painting: false,
            texture: None,
            error: None,
            images: Images::new(),
            image_revision: 0,
            requested: HashSet::new(),
            pending: VecDeque::new(),
            fetching: false,
            unavailable: 0,
            allow_remote,
            consent: false,
            hint: None,
            auth_copied: false,
        }
    }

    pub(super) fn refresh_message(
        &mut self,
        message: Arc<Value>,
        allow_remote: bool,
        colors: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.allow_remote != allow_remote || !super::thread::same_body(&self.message, &message) {
            return false;
        }
        if self.message["authCandidate"] != message["authCandidate"] {
            self.auth_copied = false;
        }
        self.reader_colors = colors;
        self.message = message;
        cx.notify();
        true
    }

    pub(super) fn set_zoom(&mut self, zoom: u16, cx: &mut Context<Self>) {
        self.zoom = zoom;
        cx.notify();
    }

    fn enqueue_images(&mut self, cx: &mut Context<Self>) {
        let Some(body) = &self.prepared else { return };
        let allow =
            self.consent || (self.allow_remote && self.message["security"]["encrypted"] != true);
        for (index, src) in body.images.iter().enumerate() {
            if (allow || !matches!(src, ImageSource::Remote(_))) && self.requested.insert(index) {
                self.pending.push_back(index);
            }
        }
        self.load_next(cx);
    }

    fn load_next(&mut self, cx: &mut Context<Self>) {
        if self.fetching {
            return;
        }
        while let Some(index) = self.pending.pop_front() {
            let source = &self.prepared.as_ref().unwrap().images[index];
            self.fetching = true;
            let (method, params) = match source {
                ImageSource::Embedded(data) => {
                    self.receive_asset(index, Some(data.clone()), cx);
                    return;
                }
                ImageSource::Remote(url) => ("remoteImage", json!([url, self.consent])),
                ImageSource::ContentId(cid) => {
                    let attachment = self.message["attachments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|a| {
                            a["cid"]
                                .as_str()
                                .is_some_and(|s| s.trim_matches(['<', '>']) == cid)
                                && a["size"].as_u64().unwrap_or(u64::MAX)
                                    <= mail::MAX_IMAGE_BYTES as u64
                                && matches!(
                                    a["type"].as_str(),
                                    Some("image/png" | "image/jpeg" | "image/gif" | "image/webp")
                                )
                        });
                    let Some(attachment) = attachment else {
                        self.unavailable += 1;
                        self.fetching = false;
                        continue;
                    };
                    (
                        "inlineImage",
                        json!([self.message["accountId"], attachment]),
                    )
                }
            };
            self.client
                .call(cx, method, params, move |view, result, cx| {
                    view.receive_asset(
                        index,
                        result.ok().and_then(|v| {
                            if let Value::String(s) = v {
                                Some(s)
                            } else {
                                None
                            }
                        }),
                        cx,
                    );
                });
            return;
        }
        if !self.images.is_empty() {
            self.image_revision = self.images.len();
        }
        cx.notify();
    }

    fn receive_asset(&mut self, index: usize, data: Option<String>, cx: &mut Context<Self>) {
        let task = cx
            .background_executor()
            .spawn(async move { data.and_then(|s| RasterAsset::from_data_url(&s)) });
        cx.spawn(async move |entity, cx| {
            let asset = task.await;
            let _ = entity.update(cx, |view, cx| {
                let stored: usize = view.images.values().map(RasterAsset::byte_len).sum();
                if let Some(asset) =
                    asset.filter(|a| a.byte_len() + stored <= mail::MAX_MESSAGE_IMAGE_BYTES)
                {
                    view.images.insert(index, asset);
                } else {
                    view.unavailable += 1;
                }
                view.fetching = false;
                view.load_next(cx);
            });
        })
        .detach();
    }

    fn request_layout(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        self.desired = Some(layout);
        if self.painting || self.completed == Some(layout) || self.text_mode {
            return;
        }
        let Some(prepared) = self.prepared.clone() else {
            return;
        };
        self.painting = true;
        let images = self.images.clone();
        let task = cx.background_executor().spawn(async move {
            let zoom = f32::from(layout.zoom) / 100.;
            let scale = layout.scale as f32 / 100.;
            mail::render(
                &prepared,
                &images,
                layout.width as f32 / zoom,
                zoom * scale,
                layout.colors,
            )
            .map(|r| Texture::new(r, layout))
        });
        cx.spawn_in(window, async move |entity, cx| {
            let result = task.await;
            let _ = entity.update_in(cx, |view, window, cx| {
                view.painting = false;
                if view.desired == Some(layout) {
                    view.completed = Some(layout);
                    if let Some(old) = view.texture.take() {
                        old.release(window, cx);
                    }
                    match result {
                        Ok(texture) => {
                            view.texture = Some(texture);
                            view.error = None;
                        }
                        Err(error) => view.error = Some(error),
                    }
                } else if let Some(next) = view.desired {
                    view.request_layout(next, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn measure(&self, s: Skin, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.weak_entity();
        let current = self.desired;
        let scale = (window.scale_factor() * 100.).round() as u32;
        let zoom = self.zoom;
        let colors = Appearance {
            dark: s.bg.l < 0.5,
            use_reader_colors: self.reader_colors,
            background: rgb8(s.bg),
            foreground: rgb8(s.text),
            accent: rgb8(s.accent),
        };
        let revision = self.image_revision;
        canvas(
            move |bounds, window, cx| {
                let width = f32::from(bounds.size.width).round() as u32;
                let layout = Layout {
                    width,
                    scale,
                    zoom,
                    colors,
                    revision,
                };
                if width >= 32 && current != Some(layout) {
                    window.defer(cx, move |window, cx| {
                        let _ =
                            entity.update(cx, |view, cx| view.request_layout(layout, window, cx));
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(px(1.))
    }

    fn frame(&self, texture: &Texture, cx: &mut Context<Self>) -> Div {
        let mut paper = div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .h(px(texture.height))
            .flex_shrink_0()
            .overflow_hidden();
        for (image, height) in &texture.tiles {
            paper = paper.child(
                img(image.clone())
                    .w_full()
                    .h(px(*height))
                    .flex_shrink_0()
                    .object_fit(ObjectFit::Fill),
            );
        }
        if self.preview_only {
            return paper;
        }
        for (i, region) in texture.links.iter().enumerate() {
            let target = region.target.clone();
            let zoom = texture.zoom;
            paper = paper.child(
                div()
                    .id(("reader-link", i))
                    .absolute()
                    .left(px(region.x * zoom))
                    .top(px(region.y * zoom))
                    .w(px(region.width * zoom))
                    .h(px(region.height * zoom))
                    .cursor_pointer()
                    .tooltip({
                        let target = target.clone();
                        move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(target.clone()).build(w, cx)
                        }
                    })
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.confirm_link(&target, window, cx)
                    })),
            );
        }
        paper
    }

    pub(super) fn run_auth_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match Auth::from_message(&self.message) {
            Some(Auth::Code(value)) => self.copy_auth(&value, cx),
            Some(Auth::Link(target)) => self.confirm_link(&target, window, cx),
            None => {}
        }
    }

    fn copy_auth(&mut self, value: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(value.to_owned()));
        self.auth_copied = true;
        cx.notify();
    }

    fn auth_action(&self, s: Skin, cx: &mut Context<Self>) -> Option<Div> {
        let auth = Auth::from_message(&self.message)?;
        let (heading, copy) = match &auth {
            Auth::Code(_) => ("Verification code", "Copy code"),
            Auth::Link(_) => ("Verification link", "Copy link"),
        };
        let value = auth.value().to_owned();
        let copied = value.clone();
        let mut actions = div().flex().flex_wrap().items_center().gap_2().child(
            button(
                "reader-copy-auth",
                if self.auth_copied { "Copied" } else { copy },
                s,
            )
            .tab_index(0)
            .on_click(cx.listener(move |view, _, _, cx| view.copy_auth(&copied, cx))),
        );
        if let Auth::Link(target) = auth {
            let candidate = &self.message["authCandidate"];
            let label = match candidate["action"].as_str() {
                Some("signIn") => "Sign in",
                Some("verifyEmail") => "Verify email",
                Some("verify") => "Verify",
                Some("resetPassword") => "Reset password",
                _ => "Open link",
            };
            actions = actions.child(button("reader-open-auth", label, s).tab_index(0).on_click(
                cx.listener(move |view, _, window, cx| view.confirm_link(&target, window, cx)),
            ));
        }
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .w_full()
                .p_3()
                .rounded_lg()
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_xs().text_color(s.muted).child(heading))
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .text_color(s.strong)
                                .child(value.to_owned()),
                        ),
                )
                .child(actions),
        )
    }

    fn controls(&self, has_rich: bool, mode_text: bool, s: Skin, cx: &mut Context<Self>) -> Div {
        let mut tools = div().flex().flex_wrap().items_center().gap_2();
        if has_rich && self.error.is_none() {
            tools = tools.child(
                button(
                    "body-format",
                    if self.text_mode {
                        "View formatted"
                    } else {
                        "Select text"
                    },
                    s,
                )
                .tab_index(0)
                .on_click(cx.listener(|view, _, _, cx| {
                    view.text_mode = !view.text_mode;
                    view.desired = None;
                    cx.notify();
                })),
            );
        }
        tools = tools.child(button("body-copy", "Copy text", s).tab_index(0).on_click(
            cx.listener(|view, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(view.plain.to_string()));
                view.hint = Some("Text copied");
                cx.notify();
            }),
        ));
        if self.prepared.as_ref().is_some_and(|b| b.designed) && s.bg.l < 0.5 && !mode_text {
            tools = tools.child(
                button(
                    "body-colors",
                    if self.reader_colors {
                        "Sender colors"
                    } else {
                        "Reader colors"
                    },
                    s,
                )
                .tab_index(0)
                .on_click(cx.listener(|view, _, _, cx| {
                    view.reader_colors = !view.reader_colors;
                    cx.notify();
                })),
            );
        }
        if let Some(hint) = self.hint {
            tools = tools.child(div().text_xs().text_color(s.muted).child(hint));
        }
        if self.unavailable > 0 && !self.fetching {
            tools = tools.child(
                div()
                    .text_xs()
                    .text_color(s.muted)
                    .child("Some images are unavailable."),
            );
        }
        tools
    }

    fn confirm_link(&mut self, target: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = mail::safe_link(target) else {
            return;
        };
        let choice = window.prompt(
            PromptLevel::Info,
            "Open this link?",
            Some(&url),
            &["Cancel", "Open link"],
            cx,
        );
        cx.spawn(async move |entity, cx| {
            if choice.await == Ok(1) {
                let _ = entity.update(cx, |view, cx| {
                    if url.starts_with("mailto:") {
                        cx.emit(OpenMailto(url));
                        return;
                    }
                    view.client
                        .call(cx, "openExternal", json!([url]), |view, result, cx| {
                            view.hint = result.err().map(|_| "Could not open this link.");
                            cx.notify();
                        });
                });
            }
        })
        .detach();
    }
}

fn rgb8(c: Hsla) -> [u8; 3] {
    let c = c.to_rgb();
    [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8)
}

fn plain_body_html(text: &str) -> String {
    let mut html = "<div style=\"white-space:pre-wrap\">".to_owned();
    for token in text.split_inclusive(char::is_whitespace) {
        let url = token
            .trim_end()
            .trim_end_matches(['.', ',', ';', ':', '!', ')', ']']);
        if let Some(target) = mail::safe_link(url) {
            html.push_str(&format!(
                "<a href=\"{}\">{}</a>{}",
                mail::escape_text(&target),
                mail::escape_text(url),
                mail::escape_text(&token[url.len()..])
            ));
        } else {
            html.push_str(&mail::escape_text(token));
        }
    }
    html.push_str("</div>");
    html
}

impl Render for Body {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = skin(cx);
        let mut content = div()
            .relative()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3();
        if self.preview_only
            && (self.loading
                || self.message["html"]
                    .as_str()
                    .is_none_or(|s| s.trim().is_empty()))
        {
            return content;
        }
        if self.loading {
            return content.child("Loading message…");
        }
        let has_rich = self.prepared.is_some();
        let mode_text = self.text_mode || !has_rich || self.error.is_some();
        if !self.preview_only
            && let Some(auth) = self.auth_action(s, cx)
        {
            content = content.child(auth);
        }
        if !self.preview_only
            && let Some(p) = &self.prepared
        {
            let blocked = p.images.iter().enumerate().any(|(i, src)| {
                matches!(src, ImageSource::Remote(_)) && !self.requested.contains(&i)
            });
            if blocked {
                let encrypted = self.message["security"]["encrypted"] == true;
                let mut notice = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .text_color(s.muted);
                if encrypted {
                    notice = notice.child("Remote images are hidden in encrypted mail. Loading them can reveal when you read it.")
                        .child(button("body-images","Load images",s).tab_index(0).on_click(cx.listener(|view,_,_,cx| {
                            view.consent=true; view.enqueue_images(cx); cx.notify();
                        })));
                } else {
                    notice = notice.child("Remote images are off in Settings.");
                }
                content = content.child(notice);
            }
        }
        if let Some(error) = self.error {
            content = content.child(div().text_sm().text_color(s.muted).child(error));
        }
        if has_rich && !self.text_mode {
            content = content.child(self.measure(s, window, cx));
        }
        if !mode_text && let Some(texture) = &self.texture {
            content = content.child(self.frame(texture, cx));
        } else {
            // Keep the body readable while the first formatted frame is being painted.
            content = content.child(
                TextView::html(
                    ("body-selectable", cx.entity_id()),
                    self.selection_html.clone(),
                    window,
                    cx,
                )
                .selectable(true)
                .text_size(px(15. * f32::from(self.zoom) / 100.)),
            );
            if mode_text
                && !self.preview_only
                && let Some(p) = &self.prepared
            {
                for (i, target) in p.links.iter().enumerate() {
                    let target = target.clone();
                    content = content.child(
                        div()
                            .id(("text-link", i))
                            .tab_index(0)
                            .text_color(s.accent)
                            .text_sm()
                            .cursor_pointer()
                            .child(target.clone())
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.confirm_link(&target, window, cx)
                            })),
                    );
                }
            }
        }
        if self.preview_only {
            content
        } else {
            content.child(self.controls(has_rich, mode_text, s, cx))
        }
    }
}
