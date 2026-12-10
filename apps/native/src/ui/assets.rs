use gpui::{AssetSource, Result, SharedString};
use gpui_component_assets::Assets as ComponentAssets;
use std::borrow::Cow;

pub struct Assets;

macro_rules! embedded_icons {
    ($($name:literal),+ $(,)?) => {
        fn icon(path: &str) -> Option<&'static [u8]> {
            match path {
                $(concat!("inlark/", $name) => Some(include_bytes!(concat!("icons/", $name, ".svg"))),)+
                _ => None,
            }
        }
    };
}

embedded_icons!(
    "arrow-up-right",
    "bold",
    "italic",
    "bullets",
    "link",
    "lock",
    "draft-status",
    "draft-alert",
    "demo-github",
    "demo-google",
    "demo-stripe",
    "demo-microsoft",
    "demo-figma",
    "demo-gitlab",
    "demo-notion",
    "mark",
    "wordmark",
    "inbox",
    "star",
    "sent",
    "drafts",
    "archive",
    "junk",
    "trash",
    "folder",
    "all",
    "search",
    "compose",
    "refresh",
    "settings",
    "filter",
    "density",
    "collapse",
    "expand",
    "attachment",
    "down",
    "right",
    "check",
    "add",
    "keys",
    "back",
    "close",
    "copy",
    "read",
    "move"
);

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = icon(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        ComponentAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        ComponentAssets.list(path)
    }
}
