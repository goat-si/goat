//! Which apps on a phone could get a custom scheme link. Any app can register any scheme, so all count,
//! and a list that may be incomplete is no answer.

use std::collections::BTreeSet;

use super::run::{ToolRunner, plist_xml, shell, simctl};

/// Every app that registers the scheme of `link` on a simulator. iOS looks at nothing else. The apps of the system come with it and cannot be
/// replaced, so only the installed ones are read.
pub(super) async fn simulator(
    runner: &dyn ToolRunner,
    udid: &str,
    link: &str,
) -> Option<Vec<String>> {
    let (scheme, _) = link.split_once(':')?;
    let listing = simctl(runner, &["listapps", udid]).await?;
    let mut found = Vec::new();
    for app in installed_apps(&listing)? {
        let folder = simctl(runner, &["get_app_container", udid, &app, "app"]).await?;
        let folder = folder.trim_end_matches('\n');
        if !folder.starts_with('/') || folder.contains('\n') {
            return None;
        }
        let info = plist_xml(runner, &format!("{folder}/Info.plist")).await?;
        if url_schemes(&info)?
            .iter()
            .any(|known| known.eq_ignore_ascii_case(scheme))
        {
            found.push(app);
        }
    }
    Some(found)
}

/// The IDs in `simctl listapps` that are not marked as apps of the system. The listing is an old style
/// property list: `"id" = { ApplicationType = User; ... };`, one entry a line.
fn installed_apps(listing: &str) -> Option<Vec<String>> {
    let mut lines = listing.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next()? != "{" {
        return None;
    }
    let mut apps = Vec::new();
    let mut open: Option<(String, bool)> = None;
    let mut depth = 1_u32;
    for line in lines {
        if line.starts_with(['}', ')']) {
            depth = depth.checked_sub(1)?;
            if depth == 1
                && let Some((app, false)) = open.take()
            {
                apps.push(app);
            }
            continue;
        }
        let entry = line
            .split_once(" =")
            .map(|(key, value)| (key, value.trim()));
        if depth == 1 {
            let (id, "{") = entry? else {
                return None;
            };
            open = Some((id.trim().trim_matches('"').to_owned(), false));
        }
        if line.ends_with(['{', '(']) {
            depth += 1;
        } else if depth == 2
            && entry == Some(("ApplicationType", "System;"))
            && let Some((_, system)) = &mut open
        {
            *system = true;
        }
    }
    (depth == 0 && open.is_none()).then_some(apps)
}

/// Every `CFBundleURLSchemes` entry of an `Info.plist` in XML.
fn url_schemes(info: &str) -> Option<Vec<String>> {
    if !info.contains("<plist") || !info.contains("</plist>") {
        return None;
    }
    let mut schemes = Vec::new();
    for after in info.split("<key>CFBundleURLSchemes</key>").skip(1) {
        let after = after.trim_start();
        if after.starts_with("<array/>") {
            continue;
        }
        let (list, _) = after.strip_prefix("<array>")?.split_once("</array>")?;
        for entry in list.split("<string>").skip(1) {
            schemes.push(entry.split_once("</string>")?.0.trim().to_owned());
        }
    }
    Some(schemes)
}

/// Every app Android would offer for exactly this link, for the user in front. An app can ask for one
/// host, path or query only, so another address of the same scheme would not find it.
pub(super) async fn android(
    runner: &dyn ToolRunner,
    serial: &str,
    link: &str,
) -> Option<Vec<String>> {
    let answer = shell(
        runner,
        serial,
        &[
            "cmd",
            "package",
            "query-activities",
            "--components",
            "--user",
            "current",
            "-a",
            "android.intent.action.VIEW",
            "-d",
            link,
        ],
    )
    .await?;
    let mut apps = BTreeSet::new();
    for line in answer.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line == "No activities found" {
            continue;
        }
        // Any other line means that this is not the list that was asked for.
        let (app, activity) = line.split_once('/')?;
        if app.is_empty() || activity.is_empty() || line.contains(char::is_whitespace) {
            return None;
        }
        apps.insert(app.to_owned());
    }
    (!answer.trim().is_empty()).then(|| apps.into_iter().collect())
}

#[cfg(all(test, unix))]
#[path = "phone_tools_links_tests.rs"]
mod tests;
