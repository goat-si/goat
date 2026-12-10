use super::*;

/// Parses `/usr/bin/lsappinfo list` output into running foreground GUI apps.
///
/// Only entries with `type="Foreground"` are kept, excluding background daemons and `UIElement`
/// menu-bar agents. Header lines carrying `(in front)` mark the active/frontmost app.
pub fn parse_lsappinfo_list(stdout: &str) -> Vec<RunningAppInfo> {
    let mut apps = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut cur_frontmost = false;
    let mut cur_bundle_id: Option<String> = None;
    let mut cur_bundle_path: Option<String> = None;
    let mut cur_pid: Option<u32> = None;
    let mut cur_foreground = false;

    let flush = |apps: &mut Vec<RunningAppInfo>,
                 name: &mut Option<String>,
                 frontmost: &mut bool,
                 bundle_id: &mut Option<String>,
                 bundle_path: &mut Option<String>,
                 pid: &mut Option<u32>,
                 foreground: &mut bool| {
        if *foreground && let Some(app_name) = name.take() {
            apps.push(RunningAppInfo {
                name: app_name,
                bundle_id: bundle_id.take(),
                path: bundle_path.take(),
                pid: pid.take(),
                frontmost: *frontmost,
            });
        } else {
            *name = None;
            *bundle_id = None;
            *bundle_path = None;
            *pid = None;
        }
        *frontmost = false;
        *foreground = false;
    };

    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some((name, in_front)) = parse_lsappinfo_header(trimmed) {
            flush(
                &mut apps,
                &mut cur_name,
                &mut cur_frontmost,
                &mut cur_bundle_id,
                &mut cur_bundle_path,
                &mut cur_pid,
                &mut cur_foreground,
            );
            cur_name = Some(name);
            cur_frontmost = in_front;
            continue;
        }
        if cur_name.is_none() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("bundleID=") {
            if let Some(val) = parse_quoted_value(rest) {
                cur_bundle_id = Some(val);
            }
        } else if let Some(rest) = trimmed.strip_prefix("bundle path=") {
            if let Some(val) = parse_quoted_value(rest) {
                cur_bundle_path = Some(val);
            }
        } else if let Some(rest) = trimmed.strip_prefix("pid = ") {
            if let Some(num) = rest.split_whitespace().next()
                && let Ok(p) = num.parse::<u32>()
            {
                cur_pid = Some(p);
            }
            if rest.contains("type=\"Foreground\"") {
                cur_foreground = true;
            }
        }
    }
    flush(
        &mut apps,
        &mut cur_name,
        &mut cur_frontmost,
        &mut cur_bundle_id,
        &mut cur_bundle_path,
        &mut cur_pid,
        &mut cur_foreground,
    );
    apps
}

pub(super) fn parse_lsappinfo_header(trimmed: &str) -> Option<(String, bool)> {
    // Format: `1) "Finder" ASN:0x0-0x12012: (in front)`
    let paren_idx = trimmed.find(") \"")?;
    if !trimmed[..paren_idx].chars().all(|c| c.is_ascii_digit()) || paren_idx == 0 {
        return None;
    }
    let after_open = &trimmed[paren_idx + 3..];
    let asn_marker = "\" ASN:";
    let end_quote = after_open.find(asn_marker)?;
    let name = after_open[..end_quote].replace("\\\"", "\"");
    let rest = &after_open[end_quote + asn_marker.len()..];
    let in_front = rest.contains("(in front)");
    Some((name, in_front))
}

pub(super) fn parse_quoted_value(rest: &str) -> Option<String> {
    let trimmed = rest.trim();
    if trimmed.starts_with('[') {
        return None; // e.g. `[ NULL ]`
    }
    let inner = trimmed.strip_prefix('"')?;
    let end = inner.rfind('"')?;
    let val = &inner[..end];
    (!val.is_empty()).then(|| val.to_owned())
}

/// Parsed fields from one Spotlight `mdls -plist -` `<dict>` entry or bundle `Info.plist`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlistAppMeta {
    pub bundle_id: Option<String>,
    pub display_name: Option<String>,
    pub bundle_name: Option<String>,
    pub fs_name: Option<String>,
    pub last_used_at: Option<String>,
    pub use_count: Option<u64>,
    pub is_background_only: bool,
    pub is_ui_element: bool,
}

/// Parses the XML plist emitted by `/usr/bin/mdls -plist -` (single `<dict>` for one path, or
/// `<array><dict>...</dict>...</array>` for multiple paths) paired with the corresponding `paths`.
pub fn parse_mdls_plist(xml: &str, paths: &[PathBuf]) -> Vec<InstalledAppInfo> {
    let dicts = extract_top_level_dicts(xml);
    let mut out = Vec::new();
    for (idx, dict_body) in dicts.into_iter().enumerate() {
        let Some(path) = paths.get(idx) else {
            break;
        };
        let meta = parse_plist_dict_fields(dict_body);
        let path_str = path.to_string_lossy().into_owned();
        let fs_stem = meta
            .fs_name
            .as_deref()
            .map(|n| n.strip_suffix(".app").unwrap_or(n))
            .and_then(sanitize_label)
            .or_else(|| app_stem_from_path(&path_str));
        let display_name = meta
            .display_name
            .as_deref()
            .map(|n| n.strip_suffix(".app").unwrap_or(n))
            .and_then(sanitize_label);
        let Some(primary_name) = display_name.clone().or_else(|| fs_stem.clone()) else {
            continue;
        };
        let mut aliases = Vec::new();
        push_alias(&mut aliases, &primary_name);
        if let Some(ref stem) = fs_stem {
            push_alias(&mut aliases, stem);
        }
        if let Some(ref bid) = meta.bundle_id {
            push_alias(&mut aliases, bid);
        }
        out.push(InstalledAppInfo {
            name: primary_name,
            bundle_id: meta.bundle_id,
            path: path_str,
            aliases,
            last_used_at: meta.last_used_at,
            use_count: meta.use_count,
        });
    }
    out
}

/// Parses an XML `Info.plist` file for bundle identity, display/bundle name, and background flags.
pub fn parse_info_plist_xml(xml: &str) -> PlistAppMeta {
    match extract_top_level_dicts(xml).into_iter().next() {
        Some(body) => parse_plist_dict_fields(body),
        None => PlistAppMeta::default(),
    }
}

pub(super) fn extract_top_level_dicts(xml: &str) -> Vec<&str> {
    let mut dicts = Vec::new();
    let mut pos = 0usize;
    let bytes = xml.as_bytes();
    while let Some(rel_start) = xml[pos..].find("<dict>") {
        let start = pos + rel_start + "<dict>".len();
        let mut depth = 1usize;
        let mut scan = start;
        let mut end = None;
        while scan < bytes.len() {
            let next_open = xml[scan..].find("<dict>").map(|i| scan + i);
            let next_close = xml[scan..].find("</dict>").map(|i| scan + i);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    depth += 1;
                    scan = o + "<dict>".len();
                }
                (_, Some(c)) => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(c);
                        pos = c + "</dict>".len();
                        break;
                    }
                    scan = c + "</dict>".len();
                }
                _ => {
                    pos = bytes.len();
                    break;
                }
            }
        }
        if let Some(e) = end {
            dicts.push(&xml[start..e]);
        } else {
            break;
        }
    }
    dicts
}

pub(super) fn parse_plist_dict_fields(dict_body: &str) -> PlistAppMeta {
    let mut meta = PlistAppMeta::default();
    let mut ranking_date: Option<String> = None;
    let mut fallback_date: Option<String> = None;
    let mut pos = 0usize;
    let mut depth = 0usize;

    while pos < dict_body.len() {
        let Some(lt) = dict_body[pos..].find('<').map(|i| pos + i) else {
            break;
        };
        let rest = &dict_body[lt..];
        if rest.starts_with("<dict>") || rest.starts_with("<array>") {
            depth += 1;
            pos = lt + rest.find('>').map_or(1, |i| i + 1);
            continue;
        }
        if rest.starts_with("</dict>") || rest.starts_with("</array>") {
            depth = depth.saturating_sub(1);
            pos = lt + rest.find('>').map_or(1, |i| i + 1);
            continue;
        }
        if depth > 0 {
            pos = lt + rest.find('>').map_or(1, |i| i + 1);
            continue;
        }
        if let Some(after_key) = rest.strip_prefix("<key>")
            && let Some(key_end) = after_key.find("</key>")
        {
            let key = unescape_xml(after_key[..key_end].trim());
            pos = lt + "<key>".len() + key_end + "</key>".len();
            // Advance to next tag for the value.
            let Some(val_lt) = dict_body[pos..].find('<').map(|i| pos + i) else {
                break;
            };
            let val_rest = &dict_body[val_lt..];
            if let Some(s_after) = val_rest.strip_prefix("<string>")
                && let Some(s_end) = s_after.find("</string>")
            {
                let val = unescape_xml(&s_after[..s_end]);
                pos = val_lt + "<string>".len() + s_end + "</string>".len();
                match key.as_str() {
                    "kMDItemCFBundleIdentifier" | "CFBundleIdentifier" => {
                        meta.bundle_id = sanitize_label(&val);
                    }
                    "kMDItemDisplayName" | "CFBundleDisplayName" => {
                        meta.display_name = sanitize_label(&val);
                    }
                    "CFBundleName" => {
                        meta.bundle_name = sanitize_label(&val);
                    }
                    "kMDItemFSName" => {
                        meta.fs_name = sanitize_label(&val);
                    }
                    "LSBackgroundOnly" => {
                        meta.is_background_only =
                            val.trim() == "1" || val.trim().eq_ignore_ascii_case("true");
                    }
                    "LSUIElement" => {
                        meta.is_ui_element =
                            val.trim() == "1" || val.trim().eq_ignore_ascii_case("true");
                    }
                    _ => {}
                }
            } else if let Some(i_after) = val_rest.strip_prefix("<integer>")
                && let Some(i_end) = i_after.find("</integer>")
            {
                let val = i_after[..i_end].trim();
                pos = val_lt + "<integer>".len() + i_end + "</integer>".len();
                if key == "kMDItemUseCount"
                    && let Ok(n) = val.parse::<u64>()
                {
                    meta.use_count = Some(n);
                }
            } else if let Some(d_after) = val_rest.strip_prefix("<date>")
                && let Some(d_end) = d_after.find("</date>")
            {
                let val = d_after[..d_end].trim();
                pos = val_lt + "<date>".len() + d_end + "</date>".len();
                if goat2_contracts::serde_util::is_rfc3339(val) {
                    if key == "kMDItemLastUsedDate_Ranking" {
                        ranking_date = Some(val.to_owned());
                    } else if key == "kMDItemLastUsedDate" {
                        fallback_date = Some(val.to_owned());
                    }
                }
            } else if val_rest.starts_with("<true/>") {
                pos = val_lt + "<true/>".len();
                if key == "LSBackgroundOnly" {
                    meta.is_background_only = true;
                } else if key == "LSUIElement" {
                    meta.is_ui_element = true;
                }
            } else if val_rest.starts_with("<false/>") {
                pos = val_lt + "<false/>".len();
            } else if val_rest.starts_with("<dict>") || val_rest.starts_with("<array>") {
                depth += 1;
                pos = val_lt + val_rest.find('>').map_or(1, |i| i + 1);
            } else {
                pos = val_lt + val_rest.find('>').map_or(1, |i| i + 1);
            }
        } else {
            pos = lt + rest.find('>').map_or(1, |i| i + 1);
        }
    }

    meta.last_used_at = ranking_date.or(fallback_date);
    meta
}

pub(super) fn unescape_xml(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            out.push(c);
            continue;
        }
        let mut entity = String::new();
        let mut closed = false;
        for ec in chars.by_ref() {
            if ec == ';' {
                closed = true;
                break;
            }
            entity.push(ec);
            if entity.len() > 12 {
                break;
            }
        }
        if !closed {
            out.push('&');
            out.push_str(&entity);
            continue;
        }
        match entity.as_str() {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            num if num.starts_with("#x") || num.starts_with("#X") => {
                if let Some(ch) = u32::from_str_radix(&num[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                {
                    out.push(ch);
                }
            }
            num if num.starts_with('#') => {
                if let Some(ch) = num[1..].parse::<u32>().ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            _ => {
                out.push('&');
                out.push_str(&entity);
                out.push(';');
            }
        }
    }
    out
}

/// Scans application directories (depth <= 2, without descending into `.app` bundles or symlinked
/// subdirectories) and reads XML `Info.plist` files as a zero-TCC fallback/complement to Spotlight.
pub fn scan_applications_dirs(dirs: &[PathBuf]) -> Vec<InstalledAppInfo> {
    let mut results = Vec::new();
    let mut seen_paths = HashSet::new();
    for root in dirs {
        scan_dir_for_apps(root, 0, &mut seen_paths, &mut results);
    }
    results
}

pub(super) fn scan_dir_for_apps(
    dir: &Path,
    depth: usize,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<InstalledAppInfo>,
) {
    if depth > 1 || out.len() >= MAX_DESKTOP_APPS {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = read_dir
        .take(MAX_DIR_ENTRIES)
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();

    for path in entries {
        if out.len() >= MAX_DESKTOP_APPS {
            break;
        }
        let Ok(lmeta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_app = path.extension().and_then(|e| e.to_str()) == Some("app");
        if is_app {
            // Never follow symlinked `.app` bundles: a symlink pointing into ~/Documents,
            // ~/Desktop, iCloud Drive, or a stale network volume could trigger a Files & Folders
            // prompt or stall `@` listing.
            if lmeta.file_type().is_symlink() || !lmeta.is_dir() || !seen_paths.insert(path.clone())
            {
                continue;
            }
            if let Some(app) = read_app_bundle_fallback(&path) {
                out.push(app);
            }
        } else if depth == 0 && !lmeta.file_type().is_symlink() && lmeta.is_dir() {
            // Descend one level for folders like `/Applications/Utilities` or
            // `/System/Applications/Utilities`, never following symlinked folders.
            scan_dir_for_apps(&path, depth + 1, seen_paths, out);
        }
    }
}

pub(super) fn read_app_bundle_fallback(app_path: &Path) -> Option<InstalledAppInfo> {
    let path_str = app_path.to_string_lossy().into_owned();
    let stem = app_stem_from_path(&path_str)?;
    let info_plist = app_path.join("Contents").join("Info.plist");
    let meta = read_bounded_utf8(&info_plist, MAX_INFO_PLIST_BYTES)
        .map(|xml| parse_info_plist_xml(&xml))
        .unwrap_or_default();

    if meta.is_background_only || meta.is_ui_element {
        return None;
    }
    let primary_name = meta
        .display_name
        .clone()
        .or_else(|| meta.bundle_name.clone())
        .unwrap_or_else(|| stem.clone());
    let mut aliases = Vec::new();
    push_alias(&mut aliases, &primary_name);
    if let Some(ref bn) = meta.bundle_name {
        push_alias(&mut aliases, bn);
    }
    push_alias(&mut aliases, &stem);
    if let Some(ref bid) = meta.bundle_id {
        push_alias(&mut aliases, bid);
    }

    Some(InstalledAppInfo {
        name: primary_name,
        bundle_id: meta.bundle_id,
        path: path_str,
        aliases,
        last_used_at: None,
        use_count: None,
    })
}

pub(super) fn read_bounded_utf8(path: &Path, max_bytes: usize) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let stat = file.metadata().ok()?;
    if !stat.is_file() {
        return None;
    }
    let to_read = usize::try_from(stat.len())
        .unwrap_or(max_bytes)
        .min(max_bytes);
    let mut buf = vec![0u8; to_read];
    let mut total = 0;
    while total < buf.len() {
        let n = file.read(&mut buf[total..]).ok()?;
        if n == 0 {
            break;
        }
        total += n;
    }
    buf.truncate(total);
    if buf.starts_with(b"bplist00") {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}
