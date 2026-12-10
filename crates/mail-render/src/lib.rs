//! Passive in-process HTML email rendering. A render creates a fresh DOM and
//! has access only to raster images supplied for this particular message.
mod colors;
mod prepare;
mod table_fixup;
use anyrender::{AntiAliasing, PaintScene as _, render_to_buffer};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use blitz_dom::{DocumentConfig, UserAgentStylesheet, local_name, util::Color};
use blitz_html::HtmlDocument;
use blitz_traits::{
    net::{Bytes, NetHandler, NetProvider, Request},
    shell::{ColorScheme, Viewport},
};
use image::{ImageFormat, ImageReader};
use peniko::{Fill, kurbo::Rect};
pub use prepare::{ImageSource, Prepared, escape_text, prepare, safe_link, text_excerpt};
use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

const MAX_RASTER_PIXELS: u64 = 10_000_000;
const MAX_IMAGE_PIXELS: u64 = 8_000_000;
pub const MAX_IMAGE_BYTES: usize = 6 * 1024 * 1024;
pub const MAX_MESSAGE_IMAGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct RasterAsset {
    bytes: Bytes,
    pixels: u64,
}

impl RasterAsset {
    pub fn from_data_url(value: &str) -> Option<Self> {
        let (header, data) = value.split_once(',')?;
        if !matches!(
            header.to_ascii_lowercase().as_str(),
            "data:image/png;base64"
                | "data:image/jpeg;base64"
                | "data:image/webp;base64"
                | "data:image/gif;base64"
        ) || data.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4
        {
            return None;
        }
        let bytes = STANDARD.decode(data).ok()?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return None;
        }
        let reader = ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .ok()?;
        if !matches!(
            reader.format(),
            Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif)
        ) {
            return None;
        }
        let (width, height) = reader.into_dimensions().ok()?;
        let pixels = u64::from(width) * u64::from(height);
        if pixels == 0 || pixels > MAX_IMAGE_PIXELS || width.max(height) > 8192 {
            return None;
        }
        Some(Self {
            bytes: bytes.into(),
            pixels,
        })
    }

    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }
}

pub type Images = BTreeMap<usize, RasterAsset>;
struct MemoryProvider {
    images: Images,
    remaining_pixels: Mutex<u64>,
}

impl NetProvider for MemoryProvider {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        let uri = request.url.as_str();
        let asset = uri
            .strip_prefix("inlark-image://message/")
            .and_then(|id| id.parse::<usize>().ok())
            .and_then(|id| self.images.get(&id));
        let approved = asset.filter(|a| {
            let Ok(mut budget) = self.remaining_pixels.lock() else {
                return false;
            };
            let Some(remainder) = budget.checked_sub(a.pixels) else {
                return false;
            };
            *budget = remainder;
            true
        });
        if let Some(asset) = approved {
            handler.bytes(uri.to_owned(), asset.bytes.clone());
        } else {
            handler.error(uri.to_owned(), "Image unavailable".into());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Appearance {
    pub dark: bool,
    pub use_reader_colors: bool,
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub accent: [u8; 3],
}

#[derive(Clone, Debug)]
pub struct LinkRegion {
    pub target: String,
    /// Coordinates in CSS pixels, relative to the document.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub links: Vec<LinkRegion>,
}

fn color_css([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn render(
    body: &Prepared,
    images: &Images,
    css_width: f32,
    scale: f32,
    appearance: Appearance,
) -> Result<Rendered, &'static str> {
    if !css_width.is_finite()
        || !(32.0..=4096.0).contains(&css_width)
        || !scale.is_finite()
        || !(0.5..=8.0).contains(&scale)
    {
        return Err("Unsupported reader size.");
    }
    // Serialize full DOM/paint passes across windows. Background jobs should
    // be coalesced by the view while a resize or image load is outstanding.
    static PAINT: Mutex<()> = Mutex::new(());
    let _guard = PAINT.lock().unwrap_or_else(|e| e.into_inner());
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        render_document(body, images, css_width, scale, appearance)
    }))
    .map_err(|_| "HTML rendering failed.")?
}

fn render_document(
    body: &Prepared,
    images: &Images,
    css_width: f32,
    scale: f32,
    appearance: Appearance,
) -> Result<Rendered, &'static str> {
    let adapted = body.designed && appearance.dark && appearance.use_reader_colors;
    let source_colors = body.designed && !adapted;
    let (bg, fg, accent) = if body.designed {
        ([255, 255, 255], [36, 38, 43], [90, 79, 176])
    } else {
        (
            appearance.background,
            appearance.foreground,
            appearance.accent,
        )
    };
    let padding = if body.designed { "20px" } else { "2px 0" };
    let bg_css = color_css(bg);
    let fg_css = color_css(fg);
    let accent_css = color_css(accent);
    let stylesheet = format!(
        "html,body{{background:{bg_css};color:{fg_css};margin:0;font:15px/1.65 Inter,'Segoe UI',sans-serif;overflow-wrap:anywhere}}body{{padding:{padding}}}p{{margin:0 0 14px}}img,table{{max-width:100%}}img{{height:auto}}pre{{white-space:pre-wrap}}a{{color:{accent_css}}}blockquote{{margin:12px 0;padding-left:14px;border-left:2px solid #96969b}}"
    );
    let html = format!(
        "<!doctype html><html><head><meta charset=utf-8><style>{stylesheet}</style></head><body>{}</body></html>",
        body.body
    );
    let mut ua = vec![UserAgentStylesheet::default_sheet()];
    if !body.designed && appearance.dark {
        ua.push(UserAgentStylesheet::parse(&format!("body *{{color:{fg_css}!important;background-color:transparent!important}}body a,body a *{{color:{accent_css}!important}}")));
    }
    let scale = scale.min(4096. / css_width);
    let viewport_width = (css_width * scale).round() as u32;
    let mut doc = HtmlDocument::from_html(
        &html,
        DocumentConfig {
            // Email height is content-driven. A 1 CSS pixel initial viewport avoids
            // allocating an entire window-height image for each short reply.
            viewport: Some(Viewport::new(
                viewport_width,
                scale.ceil() as u32,
                scale,
                if !source_colors && appearance.dark {
                    ColorScheme::Dark
                } else {
                    ColorScheme::Light
                },
            )),
            net_provider: Some(Arc::new(MemoryProvider {
                images: images.clone(),
                remaining_pixels: Mutex::new(16_000_000),
            })),
            ua_stylesheets: ua,
            ..Default::default()
        },
    );
    doc.resolve_at_time_origin();
    // Image responses from the synchronous in-memory provider are consumed on
    // a resolve pass before looking up the final layout of the image.
    doc.resolve_at_time_origin();
    if table_fixup::wrap_stray_table_children(doc.as_mut()) > 0 {
        doc.resolve_at_time_origin();
    }
    if adapted {
        colors::adapt(doc.as_mut(), appearance.background);
        doc.resolve_at_time_origin();
    }
    let layout = doc.as_ref().root_element().final_layout();
    let css_height = layout
        .size
        .height
        .max(layout.scrollable_overflow_rect.bottom());
    if !css_height.is_finite()
        || !(0.0..=30_000.).contains(&css_height)
        || layout.scrollable_overflow_rect.right() > css_width + 2.
    {
        return Err("The message layout does not fit the reader.");
    }
    // A long newsletter on a Retina display can exceed the allocation budget
    // at native DPI. Retain the CSS layout and reduce raster resolution down
    // to one pixel per CSS pixel before falling back to selectable text.
    let max_scale = ((MAX_RASTER_PIXELS - 32_768) as f32 / (css_width * css_height)).sqrt();
    if max_scale < scale.min(1.) {
        return Err("Message exceeds the image layout limit.");
    }
    let paint_scale = scale.min(max_scale);
    let width = (css_width * paint_scale).round().max(1.) as u32;
    let height = (css_height * paint_scale).ceil().max(1.) as u32;
    if height > 30_000 || u64::from(height) * u64::from(width) > MAX_RASTER_PIXELS {
        return Err("Message exceeds the image layout limit.");
    }
    let mut links = Vec::new();
    let mut nodes = vec![doc.as_ref().root_node().id];
    while let Some(id) = nodes.pop() {
        let Some(node) = doc.as_ref().get_node(id) else {
            continue;
        };
        nodes.extend(node.children.iter().rev().copied());
        let Some(target) = node
            .element_data()
            .and_then(|el| el.attr(local_name!("href")))
            .and_then(safe_link)
        else {
            continue;
        };
        for rect in doc.as_ref().node_client_rects(id) {
            if rect.width > 0. && rect.height > 0. && links.len() < 1024 {
                links.push(LinkRegion {
                    target: target.clone(),
                    x: rect.x as f32,
                    y: rect.y as f32,
                    width: rect.width as f32,
                    height: rect.height as f32,
                });
            }
        }
    }
    let rgba = render_to_buffer::<VelloCpuImageRenderer, _>(
        |scene| {
            scene.fill(
                Fill::NonZero,
                Default::default(),
                Color::from_rgb8(bg[0], bg[1], bg[2]),
                Default::default(),
                &Rect::new(0., 0., width.into(), height.into()),
                AntiAliasing::Enabled,
            );
            blitz_paint::paint_scene(scene, doc.as_mut(), paint_scale.into(), width, height, 0, 0);
        },
        width,
        height,
    );
    Ok(Rendered {
        width,
        height,
        rgba,
        links,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const LIGHT: Appearance = Appearance {
        dark: false,
        use_reader_colors: false,
        background: [255; 3],
        foreground: [32; 3],
        accent: [92, 82, 178],
    };

    #[test]
    fn only_passive_mail_and_approved_destinations_survive() {
        let p = prepare(r#"<style>p{color:red}</style><p onclick='x'>Hello <b>reader</b></p><script>hidden</script><img src='https://images.example.test/beacon' width='1' height='1'><img src='cid:diagram' alt='Diagram'><a href='https://example.test/guide'>Guide</a><a href='file:///tmp/x'>File</a><div style='padding:8px;background:url(file:///x)'>Done</div>"#).unwrap();
        assert_eq!(p.images, [ImageSource::ContentId("diagram".into())]);
        assert_eq!(p.links, ["https://example.test/guide"]);
        assert!(p.text.contains("Hello reader") && p.text.contains("Diagram"));
        for forbidden in ["onclick", "<script", "hidden", "file:", "url(", "beacon"] {
            assert!(!p.body.contains(forbidden));
        }
        for link in [
            "javascript:x",
            "data:text/plain,x",
            "https://user@example.test/",
            "//example.test/",
            "mailto:x%0abcc:y",
        ] {
            assert!(safe_link(link).is_none());
        }
    }

    #[test]
    fn renders_colored_table_and_links_reflow_at_reader_width() {
        let p = prepare("<table width='100%' bgcolor='#3579ac'><tr><td style='padding:8%'><p>A synthetic garden journal with a longer paragraph about the autumn harvest, the old greenhouse and the new trees.</p><a href='https://example.test/garden'>Garden journal</a></td></tr></table>").unwrap();
        let wide = render(&p, &Images::new(), 420., 1., LIGHT).unwrap();
        let narrow = render(&p, &Images::new(), 200., 1., LIGHT).unwrap();
        assert!(narrow.height > wide.height);
        assert!(
            wide.rgba
                .chunks_exact(4)
                .any(|p| p == [0x35, 0x79, 0xac, 255])
        );
        assert!(
            wide.links
                .iter()
                .any(|r| r.target == "https://example.test/garden"
                    && r.width > 0.
                    && r.y < wide.height as f32)
        );
    }

    #[test]
    fn scaling_changes_raster_density_and_preserves_link_coordinates() {
        let p = prepare("<div style='padding:14px'><a href='https://example.test/guide' style='display:block;width:60px;height:24px;background:#1a705c'>Read</a></div>").unwrap();
        let single = render(&p, &Images::new(), 240., 1., LIGHT).unwrap();
        let double = render(&p, &Images::new(), 240., 2., LIGHT).unwrap();
        assert_eq!(single.width * 2, double.width);
        assert!(single.height.abs_diff(double.height / 2) <= 1);
        let a = &single.links[0];
        let b = &double.links[0];
        assert!((a.x - b.x).abs() < 1. && (a.y - b.y).abs() < 1.);
        for (frame, density) in [(&single, 1.), (&double, 2.)] {
            let x = ((a.x + a.width - 3.) * density) as u32;
            let y = ((a.y + a.height - 3.) * density) as u32;
            let offset = ((y * frame.width + x) * 4) as usize;
            assert_eq!(frame.rgba[offset..offset + 4], [26, 112, 92, 255]);
        }
    }

    #[test]
    fn dark_reader_colors_keep_brand_fills_and_restore_light_paper() {
        let p=prepare("<table width='100%' bgcolor='#ffffff'><tr><td bgcolor='#df104c' style='height:24px;color:#ffffff'>Garden journal</td></tr></table>").unwrap();
        let dark = Appearance {
            dark: true,
            use_reader_colors: true,
            background: [23, 23, 24],
            foreground: [222; 3],
            accent: [176, 155, 241],
        };
        let adapted = render(&p, &Images::new(), 300., 1., dark).unwrap();
        let original = render(
            &p,
            &Images::new(),
            300.,
            1.,
            Appearance {
                use_reader_colors: false,
                ..dark
            },
        )
        .unwrap();
        let count = |r: &Rendered, c: [u8; 4]| r.rgba.chunks_exact(4).filter(|p| **p == c).count();
        assert!(count(&adapted, [23, 23, 24, 255]) > 200);
        assert!(count(&adapted, [223, 16, 76, 255]) > 200);
        assert!(count(&original, [255; 4]) > 200);
        assert_eq!(adapted.height, original.height);
    }

    #[test]
    fn limits_excessive_layout_before_painting() {
        assert!(prepare(&"<div>".repeat(100)).is_err());
        let p = prepare("<p style='height:8192px'>Synthetic long document</p>").unwrap();
        assert!(render(&p, &Images::new(), 1500., 2., LIGHT).is_err());
        assert!(RasterAsset::from_data_url("data:image/svg+xml;base64,PHN2Zy8+").is_none());
    }

    #[test]
    fn paints_only_supplied_raster_image() {
        use image::ImageEncoder as _;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[28, 196, 86, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        let asset =
            RasterAsset::from_data_url(&format!("data:image/png;base64,{}", STANDARD.encode(png)))
                .unwrap();
        let p = prepare("<img src='cid:leaf' width='24' height='24' alt='Leaf'>").unwrap();
        let empty = render(&p, &Images::new(), 230., 1., LIGHT).unwrap();
        let loaded = render(&p, &[(0, asset)].into(), 230., 1., LIGHT).unwrap();
        let green = |p: &Rendered| {
            p.rgba
                .chunks_exact(4)
                .any(|v| v[1] > 170 && v[0] < 60 && v[2] < 130)
        };
        assert!(!green(&empty));
        assert!(green(&loaded));
    }
}
