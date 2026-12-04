/// The image types a reply may carry (the same values as ScreenCellImageMime).
pub const APP_IMAGE_MIME_TYPES: [&str; 2] = ["image/png", "image/jpeg"];

/// Longest image_ref accepted.
pub const APP_IMAGE_REF_MAX: usize = 128;

/// A screenshot returned beside a reply value, as v1 returns reply.image beside the metadata.
///
/// Engine obligations (owner ruling; the host cannot check pixels):
/// - the frame has passed capture-time redaction under P3-V's rules: secure-input fields
///   masked and capture-excluded windows left out;
/// - no image at all while secure input or a secure field is focused, or while the screen
///   pause is private: answer a typed refusal (NotSent) or a value without imageRef instead.
///
/// Host rules: image_ref is 1-128 visible ASCII characters and equals value.imageRef;
/// mime_type is one of [APP_IMAGE_MIME_TYPES]; the bytes count against the cell's image
/// budget ([AppLimits::image_bytes]); the image reaches the model only in the live tool result
/// and only when the cell returns its imageRef; it is never written to a log.
#[derive(Clone, PartialEq, Eq)]
pub struct AppImage {
    pub image_ref: String,
    pub mime_type: &'static str,
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for AppImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppImage")
            .field("image_ref", &self.image_ref)
            .field("mime_type", &self.mime_type)
            .field("bytes", &format_args!("<{} bytes>", self.bytes.len()))
            .finish()
    }
}

impl AppImage {
    /// Whether the ref and type follow the host rules above (size is checked separately).
    pub fn well_formed(&self) -> bool {
        (1..=APP_IMAGE_REF_MAX).contains(&self.image_ref.len())
            && self.image_ref.bytes().all(|b| b.is_ascii_graphic())
            && APP_IMAGE_MIME_TYPES.contains(&self.mime_type)
    }
}
