//! Building the desktop request for the screenshot, page, network, script, dialog and upload tab
//! methods.
use super::*;

/// The request for one of the screenshot, page, network, script, dialog and upload methods on a
/// resolved tab. `Err` carries the refusal reply when an argument is invalid (nothing was
/// sent).
#[allow(clippy::too_many_arguments)] // reason: the call arguments plus the call_impl locals the request sets
pub(super) fn page_request(
    method: TabMethod,
    args: &Value,
    ctx: &TabCallCtx<'_>,
    tab_ref: &ScreenTabRef,
    bad_url: &dyn Fn() -> Value,
    tabs: &Mutex<super::super::child::Bindings>,
    staged_upload_roots: &mut Option<Vec<std::path::PathBuf>>,
    staged_upload_dirs: &mut Vec<super::super::upload_guard::StagedUploadDir>,
) -> Result<ScreenTabRequest, (Value, bool)> {
    Ok(match method {
        TabMethod::Screenshot => {
            let region = match args.get("region") {
                None => None,
                Some(v) => {
                    let Some(obj) = v.as_object() else {
                        return Err((
                            invalid_arg(
                                "region must be an object with x, y, width, and height; nothing was sent.",
                                "Pass region: { x, y, width, height } with positive width and height.",
                            ),
                            false,
                        ));
                    };
                    let (Ok(Some(x)), Ok(Some(y)), Ok(Some(width)), Ok(Some(height))) = (
                        parse_u32_opt(obj.get("x")),
                        parse_u32_opt(obj.get("y")),
                        parse_u32_opt(obj.get("width")),
                        parse_u32_opt(obj.get("height")),
                    ) else {
                        return Err((
                            invalid_arg(
                                "region requires non-negative integer x, y and positive integer width, height; nothing was sent.",
                                "Pass region: { x, y, width, height } with x >= 0, y >= 0, width > 0, and height > 0.",
                            ),
                            false,
                        ));
                    };
                    if width == 0 || height == 0 {
                        return Err((
                            invalid_arg(
                                "region width and height must be positive; nothing was sent.",
                                "Pass region: { x, y, width, height } with width > 0 and height > 0.",
                            ),
                            false,
                        ));
                    }
                    Some(ScreenTabScreenshotRegion {
                        x,
                        y,
                        width,
                        height,
                    })
                }
            };
            let format = match args.get("format") {
                None => None,
                Some(v) => match v.as_str() {
                    Some("png") => Some(ScreenTabImageFormat::Png),
                    Some("jpeg") => Some(ScreenTabImageFormat::Jpeg),
                    _ => {
                        return Err((
                            invalid_arg(
                                "format must be \"png\" or \"jpeg\"; nothing was sent.",
                                "Omit format or pass \"png\" or \"jpeg\".",
                            ),
                            false,
                        ));
                    }
                },
            };
            let quality = match args.get("quality") {
                None => None,
                Some(v) => match v.as_u64().filter(|n| (1..=100).contains(n)) {
                    Some(q) => Some(q as u8),
                    None => {
                        return Err((
                            invalid_arg(
                                "quality must be an integer from 1 to 100; nothing was sent.",
                                "Pass quality between 1 and 100.",
                            ),
                            false,
                        ));
                    }
                },
            };
            ScreenTabRequest::Screenshot {
                tab_ref: tab_ref.clone(),
                region,
                format,
                quality,
            }
        }
        TabMethod::Claim => ScreenTabRequest::Claim {
            tab_ref: tab_ref.clone(),
        },
        TabMethod::Keep => {
            let reason = match args.get("reason") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayShortText::new) {
                    Some(r) => Some(r),
                    None => {
                        return Err((
                            invalid_arg(
                                "reason must be a non-empty string up to 256 chars without control chars; nothing was sent.",
                                "Pass a short reason or omit it.",
                            ),
                            false,
                        ));
                    }
                },
            };
            ScreenTabRequest::Keep {
                tab_ref: tab_ref.clone(),
                reason,
            }
        }
        TabMethod::Reload => {
            let Ok(ignore_cache) = parse_bool_opt(args.get("ignoreCache")) else {
                return Err((
                    invalid_arg(
                        "ignoreCache must be a boolean; nothing was sent.",
                        "Omit ignoreCache or pass true/false.",
                    ),
                    false,
                ));
            };
            ScreenTabRequest::Reload {
                tab_ref: tab_ref.clone(),
                ignore_cache,
            }
        }
        TabMethod::Status => ScreenTabRequest::Status {
            tab_ref: tab_ref.clone(),
        },
        TabMethod::ReadPage => {
            let Ok(max_chars) = parse_u32_opt(args.get("maxChars")) else {
                return Err((
                    invalid_arg(
                        "maxChars must be a non-negative integer; nothing was sent.",
                        "Pass maxChars as a positive integer.",
                    ),
                    false,
                ));
            };
            let format = match args.get("format") {
                None => None,
                Some(v) => match v.as_str() {
                    Some("markdown") => Some(ScreenTabReadFormat::Markdown),
                    Some("text") => Some(ScreenTabReadFormat::Text),
                    _ => {
                        return Err((
                            invalid_arg(
                                "format must be \"markdown\" or \"text\"; nothing was sent.",
                                "Omit format or pass \"markdown\" or \"text\".",
                            ),
                            false,
                        ));
                    }
                },
            };
            let Ok(offset) = parse_u32_opt(args.get("offset")) else {
                return Err((
                    invalid_arg(
                        "offset must be a non-negative integer; nothing was sent.",
                        "Pass offset as a non-negative integer.",
                    ),
                    false,
                ));
            };
            let revision = match args.get("revision") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayShortText::new) {
                    Some(rev) => Some(rev),
                    None => {
                        return Err((
                            invalid_arg(
                                "revision must be a non-empty string up to 256 characters; nothing was sent.",
                                "Pass the revision returned by an earlier read() call.",
                            ),
                            false,
                        ));
                    }
                },
            };
            let Ok(max_bytes) = parse_u32_opt(args.get("maxBytes")) else {
                return Err((
                    invalid_arg(
                        "maxBytes must be a non-negative integer; nothing was sent.",
                        "Pass maxBytes as a positive integer.",
                    ),
                    false,
                ));
            };
            let max_return_u32 = u32::try_from(ctx.return_bytes).unwrap_or(u32::MAX);
            let max_bytes = max_bytes.map(|n| n.min(max_return_u32));
            let Ok(settle_ms) = parse_u32_opt(args.get("settleMs")) else {
                return Err((
                    invalid_arg(
                        "settleMs must be a non-negative integer; nothing was sent.",
                        "Pass settleMs between 0 and 10000.",
                    ),
                    false,
                ));
            };
            if settle_ms.is_some_and(|ms| ms > 10_000) {
                return Err((
                    invalid_arg(
                        "settleMs must be at most 10000; nothing was sent.",
                        "Pass settleMs between 0 and 10000.",
                    ),
                    false,
                ));
            }
            let Ok(timeout_ms) = parse_u32_opt(args.get("timeoutMs")) else {
                return Err((
                    invalid_arg(
                        "timeoutMs must be a non-negative integer; nothing was sent.",
                        "Pass timeoutMs between 0 and 30000.",
                    ),
                    false,
                ));
            };
            if timeout_ms.is_some_and(|ms| ms > 30_000) {
                return Err((
                    invalid_arg(
                        "timeoutMs must be at most 30000; nothing was sent.",
                        "Pass timeoutMs between 0 and 30000.",
                    ),
                    false,
                ));
            }
            let scope = match args.get("scope") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelaySelector::new) {
                    Some(sel) => Some(sel),
                    None => {
                        return Err((
                            invalid_arg(
                                "scope must be a non-empty CSS selector up to 2048 characters; nothing was sent.",
                                "Pass a valid CSS selector for scope or omit it.",
                            ),
                            false,
                        ));
                    }
                },
            };
            let cap = safe_read_page_max_chars(ctx.return_bytes);
            let max_chars = Some(max_chars.map_or(cap, |n| n.min(cap)));
            ScreenTabRequest::ReadPage {
                tab_ref: tab_ref.clone(),
                max_chars,
                format,
                offset,
                revision,
                max_bytes,
                settle_ms,
                timeout_ms,
                scope,
            }
        }
        TabMethod::Fetch => {
            let Some(raw_url) = args.get("url").and_then(Value::as_str) else {
                return Err((bad_url(), false));
            };
            let Ok(parsed_url) = url::Url::parse(raw_url) else {
                return Err((bad_url(), false));
            };
            if !matches!(parsed_url.scheme(), "http" | "https") {
                return Err((
                    refused(
                        "blocked_url",
                        "tab.fetch only allows http:// and https:// URLs; nothing was sent.",
                        "Pass an http:// or https:// URL.",
                    ),
                    false,
                ));
            }
            let Some(url) = ScreenRelayUrl::new(raw_url) else {
                return Err((bad_url(), false));
            };
            let format = match args.get("format") {
                None => None,
                Some(v) => match v.as_str() {
                    Some("markdown") => Some(ScreenTabReadFormat::Markdown),
                    Some("text") => Some(ScreenTabReadFormat::Text),
                    _ => {
                        return Err((
                            invalid_arg(
                                "format must be \"markdown\" or \"text\"; nothing was sent.",
                                "Omit format or pass \"markdown\" or \"text\".",
                            ),
                            false,
                        ));
                    }
                },
            };
            let Ok(max_chars) = parse_u32_opt(args.get("maxChars")) else {
                return Err((
                    invalid_arg(
                        "maxChars must be a non-negative integer; nothing was sent.",
                        "Pass maxChars as a positive integer.",
                    ),
                    false,
                ));
            };
            let cap = safe_read_page_max_chars(ctx.return_bytes);
            let max_chars = Some(max_chars.map_or(cap, |n| n.min(cap)));
            ScreenTabRequest::Fetch {
                tab_ref: tab_ref.clone(),
                url,
                format,
                max_chars,
            }
        }
        TabMethod::Select => {
            let target = match parse_target(args) {
                Ok(Some(t)) => t,
                _ => {
                    return Err((
                        invalid_arg(
                            "select requires a valid element ref or selector; nothing was sent.",
                            "Pass an observed element handle or CSS selector.",
                        ),
                        false,
                    ));
                }
            };
            let value = match args.get("value") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                    Some(s) => Some(s),
                    None => {
                        return Err((
                            invalid_arg(
                                "Invalid option value for select; nothing was sent.",
                                "Pass a string value, label, or values array.",
                            ),
                            false,
                        ));
                    }
                },
            };
            let label = match args.get("label") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                    Some(s) => Some(s),
                    None => {
                        return Err((
                            invalid_arg(
                                "Invalid option label for select; nothing was sent.",
                                "Pass a string value, label, or values array.",
                            ),
                            false,
                        ));
                    }
                },
            };
            let values = match args.get("values") {
                None => None,
                Some(v) => {
                    let Some(arr) = v.as_array().filter(|a| (1..=64).contains(&a.len())) else {
                        return Err((
                            invalid_arg(
                                "values must be an array of 1 to 64 strings; nothing was sent.",
                                "Pass a non-empty array of string values.",
                            ),
                            false,
                        ));
                    };
                    let mut parsed = Vec::with_capacity(arr.len());
                    for item in arr {
                        let Some(s) = item.as_str().and_then(ScreenRelayText::new) else {
                            return Err((
                                invalid_arg(
                                    "Each entry in values must be a valid string; nothing was sent.",
                                    "Pass valid string values.",
                                ),
                                false,
                            ));
                        };
                        parsed.push(s);
                    }
                    Some(parsed)
                }
            };
            if value.is_none() && label.is_none() && values.is_none() {
                return Err((
                    invalid_arg(
                        "select requires value, label, or values; nothing was sent.",
                        "Pass value, label, or values for the option(s) to select.",
                    ),
                    false,
                ));
            }
            ScreenTabRequest::Select {
                tab_ref: tab_ref.clone(),
                target,
                value,
                label,
                values,
            }
        }
        TabMethod::Emulate => match emulate_request(args, tab_ref) {
            Ok(request) => {
                match &request {
                    ScreenTabRequest::Emulate { emulation, .. } if emulation.is_reset() => {
                        note_reset(tabs, tab_ref)
                    }
                    _ => note_emulated(tabs, tab_ref),
                }
                request
            }
            Err(refusal) => return Err((refusal, false)),
        },
        TabMethod::ClearStorage => match clear_storage_request(args, tab_ref) {
            Ok(request) => request,
            Err(refusal) => return Err((refusal, false)),
        },
        TabMethod::Network => match network_request(args, tab_ref) {
            Ok(request) => request,
            Err(refusal) => return Err((refusal, false)),
        },
        TabMethod::WsFrames => match ws_frames_request(args, tab_ref) {
            Ok(request) => request,
            Err(refusal) => return Err((refusal, false)),
        },
        TabMethod::Analyze => match analyze_request(args, tab_ref) {
            Ok(request) => request,
            Err(refusal) => return Err((refusal, false)),
        },
        TabMethod::WaitForFunction => match wait_for_function_request(args, tab_ref) {
            Ok(request) => request,
            Err(refusal) => return Err((refusal, false)),
        },
        TabMethod::Pdf => match pdf_request(args, tab_ref) {
            Ok(request) => request,
            Err(refusal) => return Err((refusal, false)),
        },
        TabMethod::ExportHar => match export_har_request(args, tab_ref) {
            Ok(request) => request,
            Err(refusal) => return Err((refusal, false)),
        },
        TabMethod::Route => match route_request(args, tab_ref, tabs) {
            Ok(request) => request,
            Err(refusal) => return Err((refusal, false)),
        },
        TabMethod::Unroute => match unroute_request(args, tab_ref) {
            Ok(request) => request,
            Err(refusal) => return Err((refusal, false)),
        },
        TabMethod::Evaluate => {
            let Some(expression) = args
                .get("expression")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .and_then(ScreenRelayText::new)
            else {
                return Err((
                    invalid_arg(
                        "evaluate requires a non-empty JavaScript expression; nothing was sent.",
                        "Pass a JavaScript expression string.",
                    ),
                    false,
                ));
            };
            if is_blocked_cookie_evaluate_expression(expression.as_str()) {
                return Err((
                    refused(
                        "redaction_refused",
                        "evaluate cannot read or modify browser cookies, storage, or credential APIs (document.cookie / cookieStore / localStorage / sessionStorage), open connections (fetch / XMLHttpRequest / WebSocket: use tab.fetch(url) to read one), list a window's or document's properties, run text as code, or create script elements or elements with a computed tag name; nothing was sent.",
                        refusal_step("redaction_refused"),
                    ),
                    false,
                ));
            }
            ScreenTabRequest::Evaluate {
                tab_ref: tab_ref.clone(),
                expression,
            }
        }
        TabMethod::Dialog => {
            let accept = match args.get("action").and_then(Value::as_str) {
                Some("accept") => true,
                Some("dismiss") => false,
                _ => {
                    return Err((
                        invalid_arg(
                            "dialog requires action \"accept\" or \"dismiss\"; nothing was sent.",
                            "Pass \"accept\" or \"dismiss\".",
                        ),
                        false,
                    ));
                }
            };
            let prompt_text = match args.get("promptText") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                    Some(s) => Some(s),
                    None => {
                        return Err((
                            invalid_arg(
                                "Invalid promptText for dialog; nothing was sent.",
                                "Pass a valid promptText string or omit it.",
                            ),
                            false,
                        ));
                    }
                },
            };
            ScreenTabRequest::Dialog {
                tab_ref: tab_ref.clone(),
                accept,
                prompt_text,
            }
        }
        TabMethod::Upload => {
            let target = match parse_target(args) {
                Ok(Some(t)) => t,
                _ => {
                    return Err((
                        invalid_arg(
                            "upload requires a valid element ref or selector; nothing was sent.",
                            "Pass an observed file input handle or CSS selector.",
                        ),
                        false,
                    ));
                }
            };
            let Some(arr) = args
                .get("files")
                .and_then(Value::as_array)
                .filter(|a| (1..=16).contains(&a.len()))
            else {
                return Err((
                    invalid_arg(
                        "upload requires 1 to 16 file paths; nothing was sent.",
                        "Pass a non-empty array of local file paths (at most 16).",
                    ),
                    false,
                ));
            };
            let mut files = Vec::with_capacity(arr.len());
            let mut roots_for_call = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(raw_path) = item.as_str() else {
                    return Err((
                        invalid_arg(
                            "Each upload file path must be 1 to 4096 characters without control characters; nothing was sent.",
                            "Pass valid file paths inside the thread's workspace.",
                        ),
                        false,
                    ));
                };
                let staged = match super::super::upload_guard::stage_upload_file_path(
                    raw_path,
                    ctx.upload_roots,
                ) {
                    Ok(staged) => staged,
                    Err(_) => {
                        return Err((
                            invalid_arg(
                                "Each upload file path must be an authorized, symlink-free, non-secret regular file inside this thread's workspace, scratch, or agent download directory; nothing was sent.",
                                "Pass a regular file path inside this thread's workspace, scratch, or agent download directory.",
                            ),
                            false,
                        ));
                    }
                };
                let Some(path) = staged.path.to_str().and_then(ScreenRelayFilePath::new) else {
                    return Err((
                        invalid_arg(
                            "Each upload file path must be 1 to 4096 characters without control characters; nothing was sent.",
                            "Pass valid file paths inside the thread's workspace.",
                        ),
                        false,
                    ));
                };
                roots_for_call.push(staged.root);
                staged_upload_dirs.push(staged.dir);
                files.push(path);
            }
            *staged_upload_roots = Some(roots_for_call);
            ScreenTabRequest::Upload {
                tab_ref: tab_ref.clone(),
                target,
                files,
            }
        }
        _ => unreachable!("call_impl routes only these tab methods here"),
    })
}
