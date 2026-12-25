//! The html.preview tool.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;

// v1 handlers.ts:27-52 and HtmlRender.ts:625-632. A preview path is read by the
// host only for a full-access caller. Keep permits with blocking reads after a timeout.
pub(super) async fn prepare_html_preview(
    host: &Host,
    caller: &Caller,
    args: &crate::html_render::preview::PreviewArgs,
) -> Result<(String, Vec<String>), Box<SurfaceResult>> {
    use crate::html_render::{HtmlRenderError, RENDER_DEADLINE, Reach, preview};
    use goat2_host_kit::fenced_files::FencedCaller;
    let full_access = host
        .store()
        .card(&caller.thread_id)
        .is_some_and(|card| card.engine.runtime_mode == RuntimeMode::FullAccess);
    let source = args.source(full_access).map_err(|e| {
        let denied = e == preview::PreviewInputError::PathDenied;
        Box::new(SurfaceResult::err(
            if denied {
                ErrorCode::PermissionDenied
            } else {
                ErrorCode::InvalidRequest
            },
            if denied {
                "capability_denied"
            } else {
                "invalid_request"
            },
            e.to_string(),
            false,
        ))
    })?;
    let data_dir = host.options().data_dir.clone();
    let fenced = FencedCaller::of(caller.thread_id.as_str());
    let result = tokio::time::timeout(RENDER_DEADLINE, async move {
        let permit = crate::core::mcp_ops::render_permits()
            .clone()
            .acquire_owned()
            .await
            .expect("preview permits are never closed");
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let files = fenced.map(|caller| caller.files()).transpose();
            let files = files.map_err(HtmlRenderError::Fence)?;
            let reach = Reach {
                internal: Some(&data_dir),
                fenced: files.as_ref(),
            };
            preview::prepare_for(source, reach, full_access)
        })
        .await
    })
    .await;
    match result {
        Ok(Ok(Ok(page))) => Ok(page),
        Ok(Ok(Err(error))) => Err(Box::new(error.into_result())),
        Ok(Err(_)) => Err(Box::new(SurfaceResult::err(
            ErrorCode::Internal,
            "orchestration_error",
            "The page could not be prepared.",
            false,
        ))),
        Err(_) => Err(Box::new(SurfaceResult::err(
            ErrorCode::Timeout,
            "preview_timeout",
            "The page could not be prepared in time; try again.",
            true,
        ))),
    }
}

pub(super) struct PreviewProfile(PathBuf);
impl Drop for PreviewProfile {
    fn drop(&mut self) {
        let path = self.0.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(move || {
                let _ = std::fs::remove_dir_all(path);
            });
        }
    }
}

pub(super) fn preview_value(
    width: u32,
    result: &crate::html_render::browser_capture::BrowserCapture,
    missing: &[String],
) -> Value {
    // Leave room for the MCP envelope under Antigravity's 8 KiB limit, including JSON escaping.
    const BUDGET: usize = 5500;
    let mut value = json!({"width": width, "contentHeight": result.content_height, "capturedHeight": result.captured_height, "consoleMessageCount": result.console_message_count, "consoleMessages": [], "missingImages": [], "missingImagesOmitted": missing.len(), "consoleMessagesOmitted": result.console_message_count, "screenshot": {"imageRef":"html-preview", "mimeType":"image/png", "width":width, "height":result.captured_height}});
    for path in missing {
        value["missingImages"]
            .as_array_mut()
            .unwrap()
            .push(json!(path));
        if value.to_string().len() > BUDGET {
            value["missingImages"].as_array_mut().unwrap().pop();
            break;
        }
    }
    value["missingImagesOmitted"] =
        json!(missing.len() - value["missingImages"].as_array().unwrap().len());
    for message in &result.console_messages {
        value["consoleMessages"]
            .as_array_mut()
            .unwrap()
            .push(json!(message));
        if value.to_string().len() > BUDGET {
            value["consoleMessages"].as_array_mut().unwrap().pop();
            break;
        }
    }
    value["consoleMessagesOmitted"] = json!(
        result
            .console_message_count
            .saturating_sub(value["consoleMessages"].as_array().unwrap().len())
    );
    value
}

pub(super) async fn handle_html_preview(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    use crate::html_render::{browser_capture, browser_install, preview, public_proxy};
    use base64::Engine as _;
    if host
        .store()
        .card(&caller.thread_id)
        .is_some_and(|card| host.card_in_plan_mode(&card))
    {
        return crate::core::plan_mode_read_only_error("html.preview");
    }
    let args: preview::PreviewArgs = match serde_json::from_value(args) {
        Ok(args) => args,
        Err(error) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                error.to_string(),
                false,
            );
        }
    };
    let (html, missing) = match prepare_html_preview(host, caller, &args).await {
        Ok(page) => page,
        Err(result) => return *result,
    };
    let data_dir = &host.options().data_dir;
    let executable = match browser_install::executable(data_dir).await {
        Ok(path) => path,
        Err(message) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "preview_browser_unavailable",
                message,
                true,
            );
        }
    };
    static BROWSERS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    let _permit = match BROWSERS
        .get_or_init(|| tokio::sync::Semaphore::new(2))
        .acquire()
        .await
    {
        Ok(permit) => permit,
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "preview_browser_unavailable",
                "Preview browser is unavailable.",
                true,
            );
        }
    };
    let root = data_dir.join("html-preview-profiles");
    static CLEANED: OnceLock<tokio::sync::Mutex<std::collections::HashSet<PathBuf>>> =
        OnceLock::new();
    {
        let mut cleaned = CLEANED
            .get_or_init(|| tokio::sync::Mutex::new(std::collections::HashSet::new()))
            .lock()
            .await;
        if !cleaned.contains(&root) {
            if browser_install::remove_stale_dirs(&root, "").await.is_err() {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "orchestration_error",
                    "Could not clean stale browser profiles.",
                    false,
                );
            }
            cleaned.insert(root.clone());
        }
    }
    let profile = root.join(format!("{:032x}", rand::random::<u128>()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if std::fs::create_dir_all(&root).is_err() || builder.create(&profile).is_err() {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "orchestration_error",
            "Could not create a browser profile.",
            false,
        );
    }
    let profile = PreviewProfile(profile);
    let proxy = match public_proxy::PublicProxy::start().await {
        Ok(proxy) => proxy,
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                "Could not start the preview proxy.",
                true,
            );
        }
    };
    let width = args.width() as u32;
    let no_sandbox = std::env::var_os("GOAT_SERVER_BROWSER_SANDBOX").is_some_and(|v| v == "0");
    let result = browser_capture::capture_html_screenshot(
        &executable,
        &html,
        width,
        args.appearance(),
        proxy.port,
        &profile.0,
        no_sandbox,
    )
    .await;
    let fake_hosts = proxy
        .fake_ip_hosts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    proxy.shutdown().await;
    let mut result = match result {
        Ok(result) => result,
        Err(error) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                error.to_string(),
                !error.is_setup_error(),
            );
        }
    };
    for (host, address) in fake_hosts {
        result.console_message_count += 1;
        result.console_messages.push(browser_capture::ConsoleMessage {
            level: "warning".into(),
            text: format!("DNS returned blocked 198.18.0.0/15 addresses, which may come from Clash or Mihomo fake-IP DNS. Inline the resource, add its host to fake-ip-filter, or switch DNS to redir-host. Affected host: {host} ({address})"),
        });
    }
    let bytes = match base64::engine::general_purpose::STANDARD.decode(&result.png) {
        Ok(bytes) => bytes,
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                "The browser returned an invalid PNG.",
                false,
            );
        }
    };
    let value = preview_value(width, &result, &missing);
    SurfaceResult::Ok {
        value,
        meta: None,
        images: vec![crate::screen::app_port::AppImage {
            image_ref: "html-preview".into(),
            mime_type: "image/png",
            bytes,
        }],
    }
}
