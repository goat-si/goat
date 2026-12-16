//! Classify runtime installations by their owner.

use super::*;

fn app_bundle(real: &str) -> Option<&str> {
    if !real.contains(".app/Contents/") {
        return None;
    }
    real.split('/').find(|s| s.ends_with(".app"))
}

/// The prefix that owns a global npm package (GOAT 1 `npmGlobalPrefixFromCommandPath`,
/// maintenanceCommandPaths.ts:91-108): the real path sits in `<prefix>/lib/node_modules/<package>/`
/// with no `node_modules` before it.
#[must_use]
pub fn npm_global_prefix(real: &str, package: &str) -> Option<String> {
    let segment = format!("/lib/node_modules/{package}/");
    let index = real.rfind(&segment)?;
    let prefix = &real[..index];
    if prefix.is_empty() || prefix.contains("/node_modules/") {
        return None;
    }
    // mise keeps tools in npm-looking layouts; only its Node runtime's globals belong to npm.
    if let Some(pos) = prefix.find("/mise/installs/") {
        let tool = prefix[pos + "/mise/installs/".len()..]
            .split('/')
            .next()
            .unwrap_or("");
        if tool != "node" {
            return None;
        }
    }
    Some(prefix.to_owned())
}

/// A manager that owns the install even where its layout looks like a global npm prefix (Homebrew
/// formulae under `Cellar/<f>/<v>/libexec/lib/node_modules`, Nix's `buildNpmPackage`, Volta's
/// package images, an app's bundled `lib/node_modules`), so it is checked before the npm kinds.
/// mise's and asdf's own Node keep their npm globals (`npm install -g` into that Node).
fn foreign_manager(name: &str, command: &str, real: &str) -> Option<String> {
    if real.starts_with("/nix/store/") {
        return Some(format!(
            "{name} at {command} lives in the Nix store; update it through Nix."
        ));
    }
    if real.contains("/mise/shims/")
        || (real.contains("/mise/installs/") && !real.contains("/mise/installs/node/"))
    {
        return Some(format!(
            "{name} at {command} is managed by mise; update it with mise."
        ));
    }
    if real.contains("/.asdf/shims/")
        || (real.contains("/.asdf/installs/") && !real.contains("/.asdf/installs/nodejs/"))
    {
        return Some(format!(
            "{name} at {command} is managed by asdf; update it with asdf."
        ));
    }
    if real.contains("/.nodenv/shims/") {
        return Some(format!(
            "{name} at {command} is a nodenv shim; GOAT cannot tell which Node's install it runs."
        ));
    }
    // Vite+'s home: `~/.vite-plus`, or the XDG data folder (`~/.local/share/vite-plus`) where its
    // `js_runtime` Node keeps the globals `vp install -g` tracks.
    if real.contains("/.vite-plus/") || real.contains("/.local/share/vite-plus/") {
        return Some(format!(
            "{name} at {command} is managed by Vite+; update it with vp."
        ));
    }
    if real.ends_with("/volta-shim") || real.contains("/.volta/") {
        return Some(format!(
            "{name} at {command} is managed by Volta; update it with volta install."
        ));
    }
    if real.contains("/Cellar/") || real.contains("/Caskroom/") {
        return Some(format!(
            "{name} at {command} is managed by Homebrew; update it with brew upgrade."
        ));
    }
    if real.contains("/yarn/global/") {
        return Some(format!(
            "{name} at {command} was installed with yarn global; update it with yarn global upgrade."
        ));
    }
    if real.contains("/.cargo/bin/") {
        return Some(format!(
            "{name} at {command} was installed with cargo; update it with cargo install."
        ));
    }
    if real.contains("/uv/tools/") {
        return Some(format!(
            "{name} at {command} was installed with uv tool; update it with uv tool upgrade."
        ));
    }
    if real.contains("/pipx/venvs/") {
        return Some(format!(
            "{name} at {command} was installed with pipx; update it with pipx upgrade."
        ));
    }
    if let Some(app) = app_bundle(real) {
        return Some(format!(
            "{name} at {command} is bundled inside {app}; update that app."
        ));
    }
    None
}

/// [foreign_manager], then the bun and pnpm layouts GOAT updates only for OpenCodex (or through
/// [bun_kind]), checked after those kinds.
fn managed_elsewhere(name: &str, command: &str, real: &str) -> Option<String> {
    if let Some(reason) = foreign_manager(name, command, real) {
        return Some(reason);
    }
    if real.contains("/.bun/install/global/") {
        return Some(format!(
            "{name} at {command} was installed with bun; update it with bun."
        ));
    }
    // pnpm's global store, or a `PNPM_HOME` wrapper the probe could not follow.
    if real.contains("/pnpm/global/")
        || real.contains("/.pnpm/")
        || real.contains("/Library/pnpm/")
        || real.contains("/.local/share/pnpm/")
    {
        return Some(format!(
            "{name} at {command} was installed with pnpm; update it with pnpm."
        ));
    }
    None
}

/// The npm that installs into `prefix` with an explicit `--prefix`: the prefix's own
/// `<prefix>/bin/npm` (whatever `npm prefix -g` reports, since a user `~/.npmrc` `prefix=` is
/// overridden by `--prefix`), else, with `path_npm_ok`, the npm on the login PATH when this user
/// may write the prefix (#4746). Err is the refusal.
fn npm_for_prefix(
    name: &str,
    cand: &Candidate,
    prefix: &str,
    path_npm_ok: bool,
) -> Result<String, String> {
    let Some(npm) = cand.npm.as_ref().filter(|n| n.prefix == prefix) else {
        return Err(format!(
            "{name} is an npm package under {prefix}, but GOAT could not check that prefix's npm."
        ));
    };
    if !npm.writable {
        return Err(format!(
            "{name} is an npm package under {prefix}, but this user cannot write {prefix}, so npm would fail with EACCES (its folders belong to another user, often root). Update it as that owner, for example with sudo and that npm, or reinstall it under a prefix this user owns."
        ));
    }
    // OpenCodex (strict, no PATH npm) runs `npm` itself without GOAT's `--prefix`, so its prefix's
    // npm must also report that prefix.
    if npm.npm_present && !path_npm_ok && npm.reported_prefix != prefix {
        let reported = if npm.reported_prefix.is_empty() {
            "nothing"
        } else {
            npm.reported_prefix.as_str()
        };
        return Err(format!(
            "{name} is an npm package under {prefix}, but {prefix}/bin/npm reports its global prefix as {reported}; GOAT will not guess which npm owns it."
        ));
    }
    if npm.npm_present {
        return Ok(format!("{prefix}/bin/npm"));
    }
    let missing =
        format!("{name} is an npm package under {prefix}, but {prefix}/bin/npm is missing");
    match npm.path_npm.as_deref() {
        Some(path_npm) if path_npm_ok && npm.writable => Ok(path_npm.to_owned()),
        Some(path_npm) if path_npm_ok => Err(format!(
            "{missing} and this user cannot write {prefix}, so the npm on the login PATH ({path_npm}) cannot install there."
        )),
        _ if path_npm_ok => Err(format!(
            "{missing} and no npm is on the login PATH, so GOAT has no npm to update it with."
        )),
        _ => Err(format!(
            "{missing}, so GOAT cannot update it with the npm that installed it."
        )),
    }
}

fn npm_kind(name: &str, cand: &Candidate, package: &'static str) -> Option<InstallKind> {
    let prefix = npm_global_prefix(&cand.real, package)?;
    Some(match npm_for_prefix(name, cand, &prefix, true) {
        Ok(npm) => InstallKind::NpmGlobal {
            prefix,
            package,
            npm,
        },
        Err(why) => InstallKind::Refused(why),
    })
}

/// A Bun global install of `package` (#4747): the real path inside
/// `<root>/install/global/node_modules/<package>/`, or the legacy link
/// `<root>/bin/<tool>` -> `../../node_modules/<package>/...` (or that folder written absolute),
/// whose package.json names `package`. None when the command is no Bun-owned copy of `package`.
fn bun_kind(name: &str, cand: &Candidate, package: &'static str) -> Option<InstallKind> {
    let bun = cand.bun.as_ref()?;
    let root_real = bun.root_real.trim_end_matches('/');
    if root_real.is_empty() {
        return None;
    }
    let in_global = cand.real.starts_with(&format!(
        "{root_real}/install/global/node_modules/{package}/"
    ));
    let legacy_dir = root_real
        .rsplit_once('/')
        .map(|(parent, _)| format!("{parent}/node_modules/{package}/"));
    let legacy = !in_global
        && legacy_dir.as_deref().is_some_and(|dir| {
            cand.real.starts_with(dir)
                && (bun
                    .link
                    .starts_with(&format!("../../node_modules/{package}/"))
                    || bun.link.starts_with(dir))
        });
    if !in_global && !legacy {
        return None;
    }
    let refused = |why: String| Some(InstallKind::Refused(why));
    if bun.package_name != package {
        return refused(format!(
            "{name} at {} sits in a Bun folder whose package.json does not name {package}, so GOAT will not update it.",
            cand.command
        ));
    }
    if bun.bun.is_empty() {
        return refused(format!(
            "{name} at {} was installed with bun, but GOAT found no bun in {}/bin or on the login PATH.",
            cand.command, bun.root
        ));
    }
    Some(InstallKind::BunGlobal {
        root: bun.root.clone(),
        bun: bun.bun.clone(),
        package,
        relink: legacy.then(|| (cand.command.clone(), bun.link.clone())),
    })
}

/// The Cursor IDE's `cursor` launcher (a shell script or `cursor.cmd` in the IDE's
/// `resources/app/bin`, or `~/.local/bin/cursor` left without an IDE) is not the standalone Cursor
/// Agent CLI GOAT's Cursor provider runs, so it never becomes a runtime row (#4749).
#[must_use]
pub fn is_cursor_ide_launcher(cand: &Candidate) -> bool {
    let base = cand
        .command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let stem = base.split('.').next().unwrap_or("");
    let real = cand.real.replace('\\', "/").to_ascii_lowercase();
    stem == "cursor"
        || real.contains("/resources/app/bin/")
        || cand
            .version_text
            .contains("No Cursor IDE installation found")
}

/// The install kind of one candidate binary, decided from its resolved real path.
#[must_use]
pub fn classify(runtime: &str, cand: &Candidate) -> InstallKind {
    if cand.windows {
        return super::super::runtime_install_windows::classify(runtime, cand);
    }
    let name = program_of(runtime).unwrap_or(runtime);
    if !cand.real.starts_with('/') {
        return InstallKind::Refused(format!(
            "GOAT could not resolve where {} really lives, so it cannot tell how {name} was installed.",
            cand.command
        ));
    }
    if runtime == OPENCODEX {
        return classify_opencodex(cand);
    }
    let real = cand.real.as_str();
    if runtime == "agy" && real.contains("/tools/antigravity-acp/") {
        return InstallKind::Refused(
            "agy is not installed as a CLI here: Antigravity runs GOAT's own managed ACP runtime. Install the standalone agy CLI to update it directly.".into(),
        );
    }
    let basename = real.rsplit('/').next().unwrap_or("");
    if runtime == "cursor"
        && (real.contains("/.grok/")
            || real
                .split('/')
                .collect::<Vec<_>>()
                .windows(2)
                .any(|parts| parts[0] == "Caskroom" && parts[1].starts_with("grok"))
            || basename.starts_with("grok"))
    {
        return InstallKind::OtherProgram(format!(
            "agent at {} is Grok's CLI, not Cursor Agent.",
            cand.command
        ));
    }
    if let Some(reason) = foreign_manager(name, &cand.command, real) {
        return InstallKind::Refused(reason);
    }
    if runtime == "pi"
        && let Some(prefix) = npm_global_prefix(real, DEPRECATED_PI_PACKAGE)
    {
        // #4751: moved to the maintained package in the same prefix, with the same npm.
        return match npm_for_prefix(name, cand, &prefix, true) {
            Ok(npm) => InstallKind::NpmMigrate {
                prefix,
                npm,
                from: DEPRECATED_PI_PACKAGE,
                to: npm_package("pi").unwrap_or(DEPRECATED_PI_PACKAGE),
            },
            Err(why) => InstallKind::Refused(format!(
                "pi at {} comes from {DEPRECATED_PI_PACKAGE}, which is deprecated and gets no updates, and GOAT cannot move it: {why}",
                cand.command
            )),
        };
    }
    if let Some(package) = npm_package(runtime)
        && let Some(kind) = npm_kind(name, cand, package).or_else(|| bun_kind(name, cand, package))
    {
        return kind;
    }
    if let Some(reason) = managed_elsewhere(name, &cand.command, real) {
        return InstallKind::Refused(reason);
    }
    if real.contains("/node_modules/") {
        return InstallKind::Refused(format!(
            "{name} at {} belongs to a node_modules folder GOAT cannot prove is a global npm install.",
            cand.command
        ));
    }
    let base = real.rsplit('/').next().unwrap_or("");
    match runtime {
        // codexStandaloneHome (CodexDriver.ts:96-108): the standalone installer's releases.
        "codex" if real.contains("/packages/standalone/") => InstallKind::SelfUpdating {
            args: &["update"],
            codex_home: real
                .find("/packages/standalone/")
                .map(|end| real[..end].to_owned())
                .filter(|home| !home.is_empty()),
        },
        // ClaudeMaintenance.ts:34-40: the native launcher links into .../claude/versions.
        "claude"
            if real.contains("/.local/share/claude/") || real.contains("/claude/versions/") =>
        {
            InstallKind::native(&["update"])
        }
        // provider-opencode driver.ts:133-140: the curl installer's own binary.
        "opencode" if real.contains("/.opencode/bin/") => {
            InstallKind::native(&["upgrade", "--method", "curl"])
        }
        // Google's installer puts agy in ~/.local/bin and replaces it on `agy update`.
        "agy" if base == "agy" && real.contains("/.local/bin/") => InstallKind::native(&["update"]),
        // Cursor's installer (https://cursor.com/install) unpacks into
        // ~/.local/share/cursor-agent/versions/<v>/ and links agent and cursor-agent to it;
        // `agent update` installs the latest release the same way (#4749).
        "cursor" if real.contains("/cursor-agent/versions/") => InstallKind::native(&["update"]),
        "grok" if real.contains("/.grok/") => InstallKind::Refused(format!(
            "grok at {} was installed with xAI's installer (x.ai/cli/install.sh); run that installer again to update it.",
            cand.command
        )),
        "omo" if base == "omo" && real.contains("/.local/bin/") => InstallKind::Refused(format!(
            "omo at {} was installed with omo's installer (get.omo.dev); run that installer again to update it.",
            cand.command
        )),
        "agy" if base != "agy" => InstallKind::Refused(format!(
            "agy is not installed as a CLI here: Antigravity runs {}.",
            cand.command
        )),
        _ => InstallKind::Refused(format!(
            "GOAT cannot tell how {name} at {} was installed, so it will not update it.",
            cand.command
        )),
    }
}

pub(super) fn is_desktop_path(cand: &Candidate) -> bool {
    cand.desktop_cli.is_some()
        || cand.source == Source::Desktop
        || cand.real.contains("/.opencodex-desktop/")
        || app_bundle(&cand.real).is_some_and(|app| app.eq_ignore_ascii_case("OpenCodex.app"))
}

fn classify_opencodex(cand: &Candidate) -> InstallKind {
    if let Some(kind) = link_child_kind(cand) {
        return kind;
    }
    if is_desktop_path(cand) {
        return InstallKind::OpenCodexDesktop;
    }
    let real = cand.real.as_str();
    if let Some(reason) = foreign_manager("OpenCodex", &cand.command, real) {
        return InstallKind::Refused(reason);
    }
    // OpenCodex's own `ocx update` runs the npm of its prefix, so that npm must be there.
    if let Some(prefix) = npm_global_prefix(real, OPENCODEX_PACKAGE) {
        return match npm_for_prefix("OpenCodex", cand, &prefix, false) {
            Ok(_) => InstallKind::OpenCodexPackage {
                installer: "npm",
                npm_prefix: Some(prefix),
            },
            Err(why) => InstallKind::Refused(why),
        };
    }
    let package = format!("/node_modules/{OPENCODEX_PACKAGE}/");
    if real.contains("/mise/") {
        return InstallKind::Refused(
            "OpenCodex is managed by mise here; update it with mise.".into(),
        );
    }
    if real.contains("/.bun/install/global/") && real.contains(&package) {
        return InstallKind::OpenCodexPackage {
            installer: "bun",
            npm_prefix: None,
        };
    }
    if (real.contains("/pnpm/global/") || real.contains("/.pnpm/")) && real.contains(&package) {
        return InstallKind::OpenCodexPackage {
            installer: "pnpm",
            npm_prefix: None,
        };
    }
    if let Some(reason) = managed_elsewhere("OpenCodex", &cand.command, real) {
        return InstallKind::Refused(reason);
    }
    // GOAT 1 installs its pinned OpenCodex release under ~/.local/share/goat/opencodex and updates
    // it itself (apps/server/src/opencodex/OpenCodexInstallation.ts:220-221 @ 916b5ccc1b2).
    if real.contains("/.local/share/goat/opencodex/") {
        return InstallKind::Refused(GOAT1_MANAGED.into());
    }
    if !real.contains("/node_modules/") && real.ends_with("/bin/ocx.mjs") {
        return InstallKind::Refused(
            "OpenCodex runs from a source checkout here; update it with git pull and bun install."
                .into(),
        );
    }
    InstallKind::Refused(format!(
        "GOAT cannot tell how OpenCodex at {} was installed (not an npm, bun or pnpm package, not OpenCodex Desktop), so it will not update it.",
        cand.command
    ))
}
