//! Resolution of saved thread attachments for native engines.

use goat2_contracts::{ChatAttachment, ThreadId};
use std::{path::PathBuf, sync::Arc};

/// Finds the saved file of an attachment, or returns `None` when it is missing.
pub type AttachmentResolver =
    Arc<dyn Fn(&ThreadId, &ChatAttachment) -> Option<PathBuf> + Send + Sync>;
