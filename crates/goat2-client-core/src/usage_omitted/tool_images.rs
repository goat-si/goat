//! The one image list of a work item: what iOS and Android draw for tool screenshots and for images
//! the agent looked at. Three sources feed it, in the order the tool reported them:
//! - an image the host kept (`attachmentId`),
//! - an inline raster image (base64),
//! - an image file the agent viewed (`viewedImagePath`). The host sends `image_omitted` for one it can
//!   serve from the workspace, and a `view_image` or image read call names the file itself.
//!
//! The viewed-file rules are those of the web client
//! (`packages/client-runtime/src/work-log/presentation.ts` `workEntriesViewedImages`).

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::omitted_parsers::{
    MAX_BLOCK_DEPTH, bool_any, is_valid_nonempty_base64, non_empty_str_any,
};
use super::screen_cell::ScreenCellDetail;

/// The host keeps at most 8 images per item, but viewed files do not count toward that.
const MAX_OUTPUT_IMAGES: usize = 32;
const MAX_VIEWED_PATH_BYTES: usize = 4096;
const VIEWED_PATH_KEYS: [&str; 2] = ["viewedImagePath", "viewed_image_path"];
const ATTACHMENT_KEYS: [&str; 3] = ["attachmentId", "attachment_id", "id"];
const MIME_KEYS: [&str; 2] = ["mimeType", "mime_type"];
const SUPPORTED_RASTER_IMAGE_MIMES: [&str; 5] = [
    "image/png",
    "image/jpeg",
    "image/jpg",
    "image/webp",
    "image/gif",
];

/// Where the bytes of an image come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolOutputImageSource {
    /// Kept by the host: ask for it by `attachment_id`.
    Attachment,
    /// The bytes are in `base64_data`.
    InlineBase64,
    /// A file the agent viewed: ask for it by `viewed_image_path`.
    ViewedFile,
}

/// Whether an image can be asked for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolOutputImageState {
    Loadable,
    /// The tool is still running, so the file may not exist yet. Show a placeholder.
    PendingTool,
    /// The log line left the output out. Fetch the item with `get_turn_item` and use its list.
    PendingFetch,
}

/// One image of a work item. SVG is never listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutputImage {
    pub index: u32,
    pub source: ToolOutputImageSource,
    pub state: ToolOutputImageState,
    pub attachment_id: Option<String>,
    pub viewed_image_path: Option<String>,
    pub mime_type: String,
    pub base64_data: Option<String>,
}

impl ToolOutputImage {
    fn attachment(attachment_id: String, mime_type: String) -> Self {
        Self {
            index: 0,
            source: ToolOutputImageSource::Attachment,
            state: ToolOutputImageState::Loadable,
            attachment_id: Some(attachment_id),
            viewed_image_path: None,
            mime_type,
            base64_data: None,
        }
    }

    fn inline(base64_data: String, mime_type: String) -> Self {
        Self {
            index: 0,
            source: ToolOutputImageSource::InlineBase64,
            state: ToolOutputImageState::Loadable,
            attachment_id: None,
            viewed_image_path: None,
            mime_type,
            base64_data: Some(base64_data),
        }
    }

    fn viewed(path: &str, state: ToolOutputImageState) -> Option<Self> {
        let path = path.trim();
        if path.is_empty() || path.len() > MAX_VIEWED_PATH_BYTES || path.contains(char::is_control)
        {
            return None;
        }
        Some(Self {
            index: 0,
            source: ToolOutputImageSource::ViewedFile,
            state,
            attachment_id: None,
            viewed_image_path: Some(path.to_owned()),
            mime_type: servable_image_mime(path)?.to_owned(),
            base64_data: None,
        })
    }
}

/// The image types the host serves from a workspace path
/// (`goat2-host-assets` `AssetService::can_serve_viewed_image_path`).
fn servable_image_mime(path: &str) -> Option<&'static str> {
    let (stem, extension) = path.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    Some(match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "apng" => "image/apng",
        _ => return None,
    })
}

/// Images in the order found, each attachment and each file once, numbered from 0.
#[derive(Default)]
struct ImageList {
    images: Vec<ToolOutputImage>,
    seen: BTreeSet<(bool, String)>,
}

impl ImageList {
    fn is_full(&self) -> bool {
        self.images.len() >= MAX_OUTPUT_IMAGES
    }

    fn push(&mut self, mut image: ToolOutputImage) {
        if self.is_full() {
            return;
        }
        let identity = match (&image.attachment_id, &image.viewed_image_path) {
            (Some(id), _) => Some((true, id.clone())),
            (None, Some(path)) => Some((false, path.clone())),
            (None, None) => None,
        };
        if identity.is_some_and(|identity| !self.seen.insert(identity)) {
            return;
        }
        image.index = u32::try_from(self.images.len()).unwrap_or(u32::MAX);
        self.images.push(image);
    }

    fn collect(&mut self, value: &Value, depth: usize) {
        if depth > MAX_BLOCK_DEPTH || self.is_full() {
            return;
        }
        match value {
            Value::Array(items) => {
                for item in items {
                    self.collect(item, depth + 1);
                }
            }
            Value::Object(obj) => {
                if is_image_block(obj) {
                    if let Some(image) = parse_image_block(obj) {
                        self.push(image);
                    }
                    return;
                }
                for key in ["content", "result", "images"] {
                    if let Some(child) = obj.get(key) {
                        self.collect(child, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }
}

/// An output block that stands for an image, also one the host left out.
pub(crate) fn is_image_block(obj: &Map<String, Value>) -> bool {
    obj.get("type").and_then(Value::as_str).is_some_and(|kind| {
        ["image", "inputImage", "image_omitted"]
            .iter()
            .any(|known| kind.eq_ignore_ascii_case(known))
    })
}

pub(crate) fn is_viewed_path_key(key: &str) -> bool {
    VIEWED_PATH_KEYS.contains(&key)
}

fn parse_image_block(obj: &Map<String, Value>) -> Option<ToolOutputImage> {
    let kind = obj.get("type").and_then(Value::as_str)?;
    if kind.eq_ignore_ascii_case("image_omitted") {
        // Without a path the host kept nothing (too large, over the limit, not an image).
        let path = non_empty_str_any(obj, &VIEWED_PATH_KEYS)?;
        return ToolOutputImage::viewed(path, ToolOutputImageState::Loadable);
    }
    if kind.eq_ignore_ascii_case("inputImage") {
        let url = non_empty_str_any(obj, &["imageUrl", "image_url"])?;
        let (mime, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
        return inline_image(mime, data);
    }
    let source = obj.get("source").and_then(Value::as_object);
    let mime = source
        .and_then(|s| non_empty_str_any(s, &["media_type", "mimeType"]))
        .or_else(|| non_empty_str_any(obj, &MIME_KEYS));
    let attachment_id =
        non_empty_str_any(obj, &ATTACHMENT_KEYS).filter(|id| is_safe_attachment_id(id));
    let data = match source {
        Some(source) => non_empty_str_any(source, &["type"])
            .filter(|kind| kind.eq_ignore_ascii_case("base64"))
            .and_then(|_| non_empty_str_any(source, &["data"])),
        None => non_empty_str_any(obj, &["data"]),
    };
    // Bytes that are already here need no request, so they win over an id.
    if let (Some(mime), Some(data)) = (mime, data)
        && let Some(image) = inline_image(mime, data)
    {
        return Some(ToolOutputImage {
            attachment_id: attachment_id.map(ToOwned::to_owned),
            ..image
        });
    }
    let mime = raster_mime(mime.unwrap_or("image/png"))?;
    Some(ToolOutputImage::attachment(attachment_id?.to_owned(), mime))
}

fn inline_image(mime: &str, data: &str) -> Option<ToolOutputImage> {
    let mime = raster_mime(mime)?;
    is_valid_nonempty_base64(data).then(|| ToolOutputImage::inline(data.to_owned(), mime))
}

fn raster_mime(mime: &str) -> Option<String> {
    let mime = mime.to_ascii_lowercase();
    SUPPORTED_RASTER_IMAGE_MIMES
        .contains(&mime.as_str())
        .then_some(mime)
}

pub(crate) fn is_safe_attachment_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Screenshots of a `screen_cell` item. Its images carry no block type.
pub(crate) fn collect_screen_cell_images(raw: Option<&Value>) -> Vec<ToolOutputImage> {
    let mut list = ImageList::default();
    for entry in raw.and_then(Value::as_array).into_iter().flatten() {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let id = non_empty_str_any(obj, &ATTACHMENT_KEYS).filter(|id| is_safe_attachment_id(id));
        let mime = raster_mime(non_empty_str_any(obj, &MIME_KEYS).unwrap_or("image/png"));
        if let (Some(id), Some(mime)) = (id, mime) {
            list.push(ToolOutputImage::attachment(id.to_owned(), mime));
        }
    }
    list.images
}

/// Whether an output lists at least one image.
pub(crate) fn output_has_images(output: &Value) -> bool {
    let mut list = ImageList::default();
    list.collect(output, 0);
    !list.images.is_empty()
}

/// A dynamic tool item as the image list reads it. A log line has the same object for both.
pub(crate) struct ToolImageItem<'a> {
    pub body: &'a Map<String, Value>,
    pub item: &'a Map<String, Value>,
    /// The output, when this item carries one.
    pub output: Option<&'a Value>,
    /// The output was left out of a log line and `get_turn_item` has not been asked yet.
    pub output_pending: bool,
    /// A `screen_run` tool lists its screenshots outside the output blocks.
    pub screen_cell: Option<&'a ScreenCellDetail>,
}

/// The image list of a dynamic tool item. A file named by the call is used only when the output
/// holds no image, so a screenshot the host kept is never listed a second time by its path.
pub(crate) fn collect_tool_images(item: ToolImageItem<'_>) -> Vec<ToolOutputImage> {
    let mut list = ImageList::default();
    if let Some(output) = item.output {
        list.collect(output, 0);
    }
    for shot in item.screen_cell.iter().flat_map(|cell| &cell.images) {
        let (id, mime) = (shot.attachment_id.clone(), shot.mime_type.clone());
        list.push(ToolOutputImage::attachment(id, mime));
    }
    if list.images.is_empty()
        && let Some(state) = item.viewed_file_state()
        && let Some(image) = item
            .viewed_file_candidates()
            .into_iter()
            .find_map(|path| ToolOutputImage::viewed(path, state))
    {
        list.push(image);
    }
    list.images
}

impl<'a> ToolImageItem<'a> {
    fn text(&self, keys: &[&str]) -> Option<&'a str> {
        non_empty_str_any(self.body, keys).or_else(|| non_empty_str_any(self.item, keys))
    }

    /// `None` when the call never opened its file.
    fn viewed_file_state(&self) -> Option<ToolOutputImageState> {
        const ERROR_KEYS: [&str; 2] = ["isError", "is_error"];
        let meta = ["outputMeta", "output_meta"]
            .iter()
            .find_map(|key| self.body.get(*key).or_else(|| self.item.get(*key)))
            .and_then(Value::as_object);
        if [Some(self.body), Some(self.item), meta]
            .into_iter()
            .flatten()
            .any(|obj| bool_any(obj, &ERROR_KEYS))
        {
            return None;
        }
        let status = self.text(&["status"]).unwrap_or("").to_ascii_lowercase();
        match status.as_str() {
            "failed" | "error" | "cancelled" | "canceled" | "interrupted" | "declined" => None,
            "idle" | "pending" | "running" | "waiting" | "in_progress" | "inprogress" => {
                Some(ToolOutputImageState::PendingTool)
            }
            _ if self.output_pending => Some(ToolOutputImageState::PendingFetch),
            _ => Some(ToolOutputImageState::Loadable),
        }
    }

    fn viewed_file_candidates(&self) -> Vec<&'a str> {
        const PATH_KEYS: [&str; 9] = [
            "path",
            "file_path",
            "filePath",
            "absolute_path",
            "absolutePath",
            "image_path",
            "imagePath",
            "target_file",
            "summary",
        ];
        let named = |obj: Option<&'a Map<String, Value>>| {
            obj.and_then(|obj| non_empty_str_any(obj, &VIEWED_PATH_KEYS))
        };
        let mut paths: Vec<&str> = [
            named(self.output.and_then(Value::as_object)),
            named(Some(self.body)),
            named(Some(self.item)),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !self
            .text(&["toolName", "tool_name", "name"])
            .is_some_and(is_image_read_tool)
        {
            return paths;
        }
        for obj in [self.body, self.item] {
            for input in ["input", "arguments"]
                .iter()
                .filter_map(|key| obj.get(*key))
            {
                let nested = input.get("arguments").unwrap_or(input);
                paths.extend([input, nested].into_iter().filter_map(|v| {
                    v.as_str()
                        .or_else(|| non_empty_str_any(v.as_object()?, &PATH_KEYS))
                }));
            }
        }
        // Codex names the viewed file only in the one-line summary.
        paths.extend(self.text(&["toolSummary", "tool_summary"]));
        paths
    }
}

/// `view_image` and the engines' file read tools, also behind a server or namespace prefix.
fn is_image_read_tool(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    let name = name.rsplit("__").next().unwrap_or(&name);
    let name = name.rsplit(['.', '/', ':']).next().unwrap_or(name);
    matches!(
        name,
        "view_image"
            | "viewimage"
            | "image_view"
            | "imageview"
            | "read_image"
            | "readimage"
            | "view"
            | "view_file"
            | "viewfile"
            | "read"
            | "read_file"
            | "readfile"
    )
}
