//! The Problem Report bundle as a `.zip` download (Settings › Developer, `POST
//! /diagnostics/problem-report.zip`).
//!
//! The archive holds only what [`crate::problem_report::build_problem_report`] already built and
//! redacted on the host, in readable parts: `README.md` (the bundle's Markdown summary),
//! `report.json` (the whole bundle) and, when the bundle has them, `diagnostics.json`,
//! `thread-outline.json` and `transcript.json`. Entries carry no local file times (the zip
//! default, 1980-01-01), so the same bundle always gives the same bytes.

use std::io::Write as _;

use serde::Serialize;
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::problem_report::ProblemReportBundle;

/// `Content-Type` of the archive.
pub const PROBLEM_REPORT_ZIP_CONTENT_TYPE: &str = "application/zip";

/// Longest report-id part kept in the file name.
const MAX_FILE_NAME_ID_CHARS: usize = 64;

/// Why the archive could not be written.
#[derive(Debug)]
pub struct ProblemReportZipError(String);

impl std::fmt::Display for ProblemReportZipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "diagnostic bundle archive: {}", self.0)
    }
}

impl std::error::Error for ProblemReportZipError {}

impl From<zip::result::ZipError> for ProblemReportZipError {
    fn from(err: zip::result::ZipError) -> Self {
        Self(err.to_string())
    }
}

impl From<std::io::Error> for ProblemReportZipError {
    fn from(err: std::io::Error) -> Self {
        Self(err.to_string())
    }
}

impl From<serde_json::Error> for ProblemReportZipError {
    fn from(err: serde_json::Error) -> Self {
        Self(err.to_string())
    }
}

/// The download's file name: `goat-diagnostics-<reportId>.zip`, the id reduced to letters,
/// digits, `-` and `_` (anything else becomes `-`).
pub fn problem_report_zip_file_name(bundle: &ProblemReportBundle) -> String {
    let id: String = bundle
        .report_id
        .chars()
        .take(MAX_FILE_NAME_ID_CHARS)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let id = if id.is_empty() {
        "report".to_owned()
    } else {
        id
    };
    format!("goat-diagnostics-{id}.zip")
}

/// Writes `bundle` (already redacted by the host) as a deflated `.zip`.
pub fn build_problem_report_zip(
    bundle: &ProblemReportBundle,
) -> Result<Vec<u8>, ProblemReportZipError> {
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("README.md", options)?;
    zip.write_all(bundle.markdown_summary.as_bytes())?;
    write_json(&mut zip, "report.json", bundle, options)?;
    if let Some(diagnostics) = &bundle.diagnostics {
        write_json(&mut zip, "diagnostics.json", diagnostics, options)?;
    }
    if let Some(outline) = &bundle.thread_outline {
        write_json(&mut zip, "thread-outline.json", outline, options)?;
    }
    if let Some(transcript) = &bundle.transcript {
        write_json(&mut zip, "transcript.json", transcript, options)?;
    }
    Ok(zip.finish()?.into_inner())
}

fn write_json(
    zip: &mut zip::ZipWriter<std::io::Cursor<Vec<u8>>>,
    name: &str,
    value: &impl Serialize,
    options: SimpleFileOptions,
) -> Result<(), ProblemReportZipError> {
    zip.start_file(name, options)?;
    let mut json = serde_json::to_vec_pretty(value)?;
    json.push(b'\n');
    zip.write_all(&json)?;
    Ok(())
}
