//! The `siteNote` tab call: reading and writing the note for the tab's origin.

use super::*;

pub(super) fn map_site_note_call_error(
    err: crate::screen::site_notes::SiteNoteError,
    write: bool,
) -> Value {
    use crate::screen::site_notes::SiteNoteError;
    match err {
        SiteNoteError::InvalidOrigin => invalid_arg(
            "A valid http/https origin is needed; nothing was sent.",
            "Navigate the tab to an http/https URL or pass an explicit http/https origin.",
        ),
        SiteNoteError::TooLarge => invalid_arg(
            &format!(
                "Site note exceeds {} UTF-8 bytes; nothing was saved.",
                crate::screen::site_notes::MAX_NOTE_BYTES
            ),
            "Keep site notes concise procedural guidance within 1024 bytes.",
        ),
        SiteNoteError::Secret => invalid_arg(
            "Do not save secrets in site notes; use tab.fillSecret() / tab.fillLogin() for passwords or handoff.create for other secrets.",
            "Remove credential values and write only non-secret procedural guidance.",
        ),
        SiteNoteError::Untouched => invalid_arg(
            if write {
                "Site notes are writable only for sites this thread has opened."
            } else {
                "Site notes are readable only for sites this thread has opened."
            },
            "Open or navigate a tab to that origin in this thread first.",
        ),
        SiteNoteError::StorageUnavailable(reason) => refused(
            "storage_unavailable",
            &format!("Site notes storage is unavailable (read-only degraded mode): {reason}"),
            "Restore read-write access to site_notes.sqlite and restart GOAT.",
        ),
        SiteNoteError::Storage(reason) => refused(
            "storage_unavailable",
            &format!("Failed to persist site note: {reason}"),
            "Retry or inspect the site_notes.sqlite file permissions and disk space.",
        ),
    }
}

pub(super) fn handle_site_note_call(
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    args: &Value,
    stored_url: Option<&str>,
) -> (Value, bool) {
    let Some(store) = ctx.site_notes else {
        return (
            refused(
                "unsupported",
                "Site notes are not configured on this host; nothing was changed.",
                "Start the host with SiteNotesStore enabled.",
            ),
            false,
        );
    };
    let is_write = method == TabMethod::WriteSiteNote;
    let explicit_origin = match args.get("origin") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let Some(normalized) = crate::screen::site_notes::origin_of(s) else {
                return (
                    map_site_note_call_error(
                        crate::screen::site_notes::SiteNoteError::InvalidOrigin,
                        is_write,
                    ),
                    false,
                );
            };
            Some(normalized)
        }
        Some(_) => {
            return (
                invalid_arg(
                    "origin must be an http/https origin string; nothing was sent.",
                    "Pass an http/https origin or omit origin to use the bound tab's origin.",
                ),
                false,
            );
        }
    };
    let tab_origin = stored_url.and_then(crate::screen::site_notes::origin_of);
    let Some(origin) = explicit_origin.or_else(|| tab_origin.clone()) else {
        return (
            map_site_note_call_error(
                crate::screen::site_notes::SiteNoteError::InvalidOrigin,
                is_write,
            ),
            false,
        );
    };

    let result_value = match method {
        TabMethod::ReadSiteNote => {
            if !store.has_touched(ctx.thread, &origin) {
                return (
                    map_site_note_call_error(
                        crate::screen::site_notes::SiteNoteError::Untouched,
                        false,
                    ),
                    false,
                );
            }
            match store.read_note(&origin) {
                Ok(note) => json!({ "note": note }),
                Err(err) => return (map_site_note_call_error(err, false), false),
            }
        }
        TabMethod::WriteSiteNote => {
            let Some(text) = args.get("text").and_then(Value::as_str) else {
                return (
                    invalid_arg(
                        "text must be a string; nothing was saved.",
                        "Pass the concise procedural site note string as text.",
                    ),
                    false,
                );
            };
            if let Err(err) = store.write_agent(ctx.thread, &origin, text) {
                return (map_site_note_call_error(err, true), false);
            }
            let mut out = json!({ "ok": true, "origin": origin });
            if tab_origin.as_deref() == Some(origin.as_str()) {
                let formatted = store
                    .read_note(&origin)
                    .ok()
                    .flatten()
                    .map(|n| crate::screen::site_notes::format_site_note(&n.origin, &n.text))
                    .unwrap_or_else(|| crate::screen::site_notes::format_site_note(&origin, text));
                out["siteNote"] = json!(formatted);
            }
            out
        }
        _ => unreachable!("handle_site_note_call only handles ReadSiteNote and WriteSiteNote"),
    };

    let mut result_payload = json!({ "v": result_value });
    let mut size = json_byte_len(&result_payload);
    if size > ctx.return_bytes
        && is_write
        && let Some(obj) = result_payload.get_mut("v").and_then(Value::as_object_mut)
    {
        obj.remove("siteNote");
        size = json_byte_len(&result_payload);
    }
    if size > ctx.return_bytes {
        return if is_write {
            (
                possibly_landed(
                    "reply_too_large",
                    "The site note was saved, but the reply exceeded the cell's return limit.",
                    "Raise returnBytes or read back the saved note with readSiteNote().",
                ),
                true,
            )
        } else {
            (
                refused(
                    "reply_too_large",
                    "The site note reply exceeded the cell's return limit.",
                    "Raise returnBytes or read a shorter note.",
                ),
                false,
            )
        };
    }
    (json!({ "result": result_payload }), is_write)
}
