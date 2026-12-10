//! Adapt light paper and low-contrast text in a private copy of the DOM.
//! Saturated fills, dark panels and raster images retain their source colors.
use blitz_dom::{BaseDocument, CopyStyleGetters as _, util::Color};
use peniko::color::{Oklab, Srgb};
use style::color::{AbsoluteColor, ColorSpace};

fn srgb(color: &AbsoluteColor) -> Color {
    Color::new(*color.to_color_space(ColorSpace::Srgb).raw_components())
}

fn css(color: Color) -> String {
    let c = color.to_rgba8();
    format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a)
}

fn over(top: Color, under: Color) -> Color {
    under
        .with_alpha(1.)
        .lerp_rect(top.with_alpha(1.), top.components[3])
}

fn contrast(a: Color, b: Color) -> f32 {
    let a = a.split().0.relative_luminance() + 0.05;
    let b = b.split().0.relative_luminance() + 0.05;
    a.max(b) / a.min(b)
}

fn paper(color: Color, base: Color) -> Color {
    let lab = color.convert::<Oklab>();
    let [l, a, b, alpha] = lab.components;
    let chroma = a.hypot(b);
    if alpha == 0. || l <= 0.5 || chroma > 0.15 || (chroma > 0.08 && l < 0.93) {
        return color;
    }
    if l > 0.999 && chroma < 0.002 {
        return base.with_alpha(alpha);
    }
    let floor = base.convert::<Oklab>().components[0];
    let new_l = floor + (1. - l) * 2. * (0.5 - floor);
    let chroma_scale = (1.6 * new_l / l).min(1.);
    peniko::color::AlphaColor::<Oklab>::new([new_l, a * chroma_scale, b * chroma_scale, alpha])
        .convert::<Srgb>()
}

fn foreground(color: Color, before: Color, after: Color, text: bool) -> Color {
    let alpha = color.components[3];
    let original = contrast(over(color, before), before);
    if text && original < 1.25 {
        return after.with_alpha(alpha);
    }
    let target = if text {
        original.powf(0.8668).max(original.min(4.5)).max(3.)
    } else {
        original.powf(0.8668)
    };
    if contrast(over(color, after), after) >= target {
        return color;
    }
    let pole = if contrast(Color::WHITE, after) >= contrast(Color::BLACK, after) {
        Color::WHITE
    } else {
        Color::BLACK
    };
    // Mixing in OKLab retains the hue as text and borders become brighter.
    let start = color.convert::<Oklab>();
    let end = pole.with_alpha(alpha).convert::<Oklab>();
    let (mut low, mut high) = (0., 1.);
    for _ in 0..12 {
        let mid = (low + high) * 0.5;
        let c = start.lerp_rect(end, mid).convert::<Srgb>();
        if contrast(over(c, after), after) < target {
            low = mid
        } else {
            high = mid
        }
    }
    start.lerp_rect(end, high).convert::<Srgb>()
}

pub(super) fn adapt(doc: &mut BaseDocument, base: [u8; 3]) {
    let base = Color::from_rgb8(base[0], base[1], base[2]);
    let mut stack = vec![(doc.root_element().id, Color::WHITE, base)];
    let mut changes = Vec::new();
    while let Some((id, parent_before, parent_after)) = stack.pop() {
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        let mut before = parent_before;
        let mut after = parent_after;
        if let Some(styles) = node.primary_styles()
            && node.element_data().is_some()
        {
            let text = styles.clone_color();
            let bg = srgb(&styles.get_background_color().resolve_to_absolute(&text));
            let mapped = paper(bg, base);
            before = over(bg, parent_before);
            after = over(mapped, parent_after);
            if bg.to_rgba8() != mapped.to_rgba8() {
                changes.push((id, "background-color", css(mapped)));
            }
            // Set each element's text explicitly. A colored button on newly
            // dark paper may still need the exact color its parent used to have.
            changes.push((
                id,
                "color",
                css(foreground(srgb(&text), before, after, true)),
            ));
            let border = node.final_layout().border;
            for (name, width, old) in [
                (
                    "border-top-color",
                    border.top,
                    styles.get_border_top_color(),
                ),
                (
                    "border-right-color",
                    border.right,
                    styles.get_border_right_color(),
                ),
                (
                    "border-bottom-color",
                    border.bottom,
                    styles.get_border_bottom_color(),
                ),
                (
                    "border-left-color",
                    border.left,
                    styles.get_border_left_color(),
                ),
            ] {
                if width > 0. {
                    let old = srgb(&old.resolve_to_absolute(&text));
                    let mapped = foreground(old, before, after, false);
                    if old.to_rgba8() != mapped.to_rgba8() {
                        changes.push((id, name, css(mapped)));
                    }
                }
            }
        }
        stack.extend(node.children.iter().map(|child| (*child, before, after)));
    }
    let mut mutator = doc.mutate();
    for (id, key, value) in changes {
        mutator.remove_style_property(id, key);
        mutator.set_style_property(id, key, &value);
    }
}
