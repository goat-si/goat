//! Why a workspace file read or write was refused: a fixed tag, message and error code.

use goat2_contracts::{AgentSurfaceErrorCode, CommandError};

/// v1 `ProjectFileFailure` (packages/contracts/src/project.ts:482-491), plus `PermissionDenied`
/// for OS `EACCES`/`EPERM` reads so the UI never shows a generic read failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFailure {
    WorkspacePathOutsideRoot,
    ResolvedPathOutsideRoot,
    SensitivePathBlocked,
    PermissionDenied,
    PathNotFile,
    BinaryFile,
    ChangedOnDisk,
    DeletedOnDisk,
    UnsupportedTextFormat,
    /// New folder: the name is taken (a file, a folder or a link).
    AlreadyExists,
    /// New folder: a segment is not a plain folder name (`create_dir::valid_folder_name_on`).
    InvalidName,
    /// A git:// address that is malformed or names nothing in this workspace.
    InvalidGitUri,
    /// A YouTube URL that is malformed, spoofed, credentialed, private/SSRF, or playlist-only.
    InvalidYouTubeUrl,
    /// File-only byte/line slice options supplied with a YouTube URL.
    YouTubeSliceOptionsUnsupported,
    /// Media asset URL: the file is over the size a media URL serves (`host_media.rs`).
    TooLarge,
    /// Media asset URL: the file is empty, not a media type GOAT serves, or its bytes do not
    /// match its extension (`host_media.rs` `verify_host_media_fd`).
    UnsupportedMedia,
    /// Bounded filesystem read timed out or targeted a path previously timed out in this session.
    TimedOut,
    OperationFailed,
}

impl FileFailure {
    pub fn tag(self) -> &'static str {
        match self {
            Self::WorkspacePathOutsideRoot => "workspace_path_outside_root",
            Self::ResolvedPathOutsideRoot => "resolved_path_outside_root",
            Self::SensitivePathBlocked => "sensitive_path_blocked",
            Self::PermissionDenied => "permission_denied",
            Self::PathNotFile => "path_not_file",
            Self::BinaryFile => "binary_file",
            Self::ChangedOnDisk => "changed_on_disk",
            Self::DeletedOnDisk => "deleted_on_disk",
            Self::UnsupportedTextFormat => "unsupported_text_format",
            Self::AlreadyExists => "already_exists",
            Self::InvalidName => "invalid_name",
            Self::InvalidGitUri => "invalid_git_uri",
            Self::InvalidYouTubeUrl => "invalid_youtube_url",
            Self::YouTubeSliceOptionsUnsupported => "youtube_slice_options_unsupported",
            Self::TooLarge => "too_large",
            Self::UnsupportedMedia => "unsupported_media",
            Self::TimedOut => "operation_timed_out",
            Self::OperationFailed => "operation_failed",
        }
    }

    /// A fixed sentence per failure: no path, no contents.
    fn message(self) -> &'static str {
        match self {
            Self::WorkspacePathOutsideRoot => "The file is outside the workspace.",
            Self::ResolvedPathOutsideRoot => "The file resolves outside the workspace.",
            Self::SensitivePathBlocked => "Access to credential and secret files is restricted.",
            Self::PermissionDenied => "Permission denied reading the file.",
            Self::PathNotFile => "The path is not a file.",
            Self::BinaryFile => "The file is binary and cannot be shown as text.",
            Self::ChangedOnDisk => "The file changed on disk.",
            Self::DeletedOnDisk => "The file was deleted on disk.",
            Self::UnsupportedTextFormat => "The file's text format is not supported.",
            Self::AlreadyExists => "A file or folder with this name already exists.",
            Self::InvalidName => "The folder name is not valid.",
            Self::InvalidGitUri => {
                "The git address is not valid, or names nothing in this workspace."
            }
            Self::InvalidYouTubeUrl => {
                "The YouTube URL is not valid or is not an allowed public/unlisted video URL."
            }
            Self::YouTubeSliceOptionsUnsupported => {
                "File-only byte or line slice options cannot be used with a YouTube URL."
            }
            Self::TooLarge => "The file is too large to show.",
            Self::UnsupportedMedia => {
                "The file is empty, in a format GOAT cannot show, or does not match its extension."
            }
            Self::TimedOut => "Reading the file timed out.",
            Self::OperationFailed => "The file operation failed.",
        }
    }

    fn code(self) -> AgentSurfaceErrorCode {
        match self {
            Self::WorkspacePathOutsideRoot
            | Self::ResolvedPathOutsideRoot
            | Self::SensitivePathBlocked
            | Self::PermissionDenied => AgentSurfaceErrorCode::PermissionDenied,
            Self::PathNotFile
            | Self::BinaryFile
            | Self::UnsupportedTextFormat
            | Self::TooLarge
            | Self::UnsupportedMedia => AgentSurfaceErrorCode::FailedPrecondition,
            Self::ChangedOnDisk | Self::AlreadyExists => AgentSurfaceErrorCode::Conflict,
            Self::InvalidName
            | Self::InvalidGitUri
            | Self::InvalidYouTubeUrl
            | Self::YouTubeSliceOptionsUnsupported => AgentSurfaceErrorCode::InvalidRequest,
            Self::DeletedOnDisk => AgentSurfaceErrorCode::NotFound,
            Self::TimedOut => AgentSurfaceErrorCode::Timeout,
            Self::OperationFailed => AgentSurfaceErrorCode::Internal,
        }
    }

    pub fn to_command_error(self) -> CommandError {
        CommandError {
            code: self.code(),
            reason: self.tag().to_owned(),
            message: self.message().to_owned(),
            retryable: matches!(self, Self::TimedOut),
            details: matches!(self, Self::BinaryFile | Self::UnsupportedTextFormat)
                .then(|| serde_json::json!({"non_text_reason": self.tag()})),
        }
    }
}
