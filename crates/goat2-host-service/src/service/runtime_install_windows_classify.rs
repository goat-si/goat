//! Classify Windows runtime installations by their owner.

use super::*;

/// What a candidate's real path says about who installed it (mirrors runtime_install's
/// managed_elsewhere for the Windows managers).
fn managed_elsewhere(name: &str, command: &str, real: &str) -> Option<String> {
    let norm = normalized(real);
    let has = |needle: &str| norm.contains(needle);
    if has("/microsoft/winget/packages/") || has("/microsoft/winget/links/") {
        return Some(format!(
            "{name} at {command} was installed with winget; update it with winget upgrade."
        ));
    }
    if has("/scoop/shims/") || has("/scoop/apps/") {
        return Some(format!(
            "{name} at {command} is managed by Scoop; update it with scoop update."
        ));
    }
    if has("/chocolatey/") {
        return Some(format!(
            "{name} at {command} is managed by Chocolatey; update it with choco upgrade."
        ));
    }
    if has("/volta/") {
        return Some(format!(
            "{name} at {command} is managed by Volta; update it with volta install."
        ));
    }
    if has("/pnpm/") || has("/.pnpm/") {
        return Some(format!(
            "{name} at {command} was installed with pnpm; update it with pnpm."
        ));
    }
    if has("/.bun/") {
        return Some(format!(
            "{name} at {command} was installed with bun; update it with bun."
        ));
    }
    if has("/windowsapps/") {
        return Some(format!(
            "{name} at {command} is a Microsoft Store app; the Store updates it."
        ));
    }
    // mise's own Node keeps its npm globals (`npm install -g` into that Node's folder).
    if has("/mise/") && !has("/mise/installs/node/") {
        return Some(format!(
            "{name} at {command} is managed by mise; update it with mise."
        ));
    }
    if has("/yarn/global/") || has("/yarn/data/global/") {
        return Some(format!(
            "{name} at {command} was installed with yarn global; update it with yarn global upgrade."
        ));
    }
    if has("/.cargo/bin/") {
        return Some(format!(
            "{name} at {command} was installed with cargo; update it with cargo install."
        ));
    }
    if has("/uv/tools/") {
        return Some(format!(
            "{name} at {command} was installed with uv tool; update it with uv tool upgrade."
        ));
    }
    if has("/pipx/venvs/") {
        return Some(format!(
            "{name} at {command} was installed with pipx; update it with pipx upgrade."
        ));
    }
    None
}

fn npm_kind(name: &str, cand: &Candidate, npm: &NpmFacts, package: &'static str) -> InstallKind {
    let prefix = &npm.prefix;
    if !npm.writable {
        return InstallKind::Refused(format!(
            "{name} is an npm package under {prefix}, but this user cannot write {prefix}, so npm would fail with EACCES. Update it as that folder's owner or reinstall it under a prefix this user owns."
        ));
    }
    let (Some(node), Some(npm_cli)) = (npm.node.as_ref(), npm.npm_cli.as_ref()) else {
        return InstallKind::Refused(format!(
            "{name} is an npm package under {prefix}, but GOAT found no npm (node.exe with npm-cli.js) to update it with."
        ));
    };
    // The update passes `--prefix <prefix>` (update_command), so an npm whose own global prefix is
    // elsewhere (a user .npmrc prefix=, #4746) still installs where this binary lives; the npm of
    // the prefix itself is preferred when one answers with it (npm_facts).
    let _ = cand;
    InstallKind::WindowsNpm {
        prefix: prefix.clone(),
        package,
        node: node.clone(),
        npm_cli: npm_cli.clone(),
    }
}

fn is_grok_cli_windows(cand: &Candidate) -> bool {
    is_grok_cli(cand)
}

fn bun_kind_windows(name: &str, cand: &Candidate, package: &'static str) -> Option<InstallKind> {
    let bun = cand.bun.as_ref()?;
    if bun.root.is_empty() {
        return None;
    }
    if bun.package_name != package {
        return None;
    }
    if !super::super::runtime_install::is_absolute_record_path(&bun.bun) {
        return Some(InstallKind::Refused(format!(
            "{name} at {} was installed with bun, but GOAT found no bun.exe in {}\\bin or on PATH.",
            cand.command, bun.root
        )));
    }
    Some(InstallKind::BunGlobal {
        root: bun.root.clone(),
        bun: bun.bun.clone(),
        package,
        relink: None,
    })
}

fn vite_plus_kind_windows(runtime: &str, name: &str, cand: &Candidate) -> Option<InstallKind> {
    let norm_real = normalized(&cand.real);
    let norm_cmd = normalized(&cand.command);
    let in_vp = norm_real.contains("/.vite-plus/")
        || norm_real.contains("/vite-plus/")
        || norm_cmd.contains("/.vite-plus/")
        || norm_cmd.contains("/vite-plus/");
    if !in_vp {
        return None;
    }
    let Some(package) = npm_package(runtime) else {
        return Some(InstallKind::Refused(format!(
            "{name} at {} is managed by Vite+; update it with vp.",
            cand.command
        )));
    };
    let Some(vp) = cand.vite_plus.as_ref() else {
        return Some(InstallKind::Refused(format!(
            "{name} at {} is managed by Vite+; update it with vp.",
            cand.command
        )));
    };
    if !vp.package_name.is_empty() && vp.package_name != package {
        return Some(InstallKind::Refused(format!(
            "{name} at {} is managed by Vite+, whose package.json names {} instead of {package}; update it with vp.",
            cand.command, vp.package_name
        )));
    }
    if !super::super::runtime_install::is_absolute_record_path(&vp.vp) {
        return Some(InstallKind::Refused(format!(
            "{name} at {} is managed by Vite+, but GOAT found no vp.exe to update it with.",
            cand.command
        )));
    }
    Some(InstallKind::VitePlusGlobal {
        vp: vp.vp.clone(),
        package,
    })
}

/// The install kind of a candidate the Windows probe found.
#[must_use]
pub fn classify(runtime: &str, cand: &Candidate) -> InstallKind {
    let name = program_of(runtime).unwrap_or(runtime);
    if cand.real.is_empty() {
        return InstallKind::Refused(format!(
            "GOAT could not resolve where {} really lives, so it cannot tell how {name} was installed.",
            cand.command
        ));
    }
    if runtime == OPENCODEX {
        // OpenCodex Remote Link's planted ocx-child.exe: its Home's, never GOAT's to update.
        if let Some(kind) = link_child_kind(cand) {
            return kind;
        }
        // OpenCodex Desktop's MSI puts its `ocx.exe` beside `opencodex-desktop.exe`; that
        // installation updates headlessly with `ocx update --desktop` (OpenCodex 2.100.4+).
        if cand.desktop_cli.is_some() {
            return InstallKind::OpenCodexDesktop;
        }
        if let Some(kind) = vite_plus_kind_windows(OPENCODEX, "OpenCodex", cand) {
            return kind;
        }
        if let Some(package) = npm_package(OPENCODEX)
            && let Some(kind) = bun_kind_windows("OpenCodex", cand, package)
        {
            return kind;
        }
        if let Some(reason) = managed_elsewhere("OpenCodex", &cand.command, &cand.real) {
            return InstallKind::Refused(reason);
        }
        if extension_of(Path::new(&cand.command)) == "ps1" {
            return InstallKind::Refused(format!(
                "PATHEXT lists .PS1 before .CMD here, so {} is what PATH finds for OpenCodex; GOAT does not start PowerShell scripts. Put .PS1 after .CMD in PATHEXT.",
                cand.command
            ));
        }
        if let Some(package) = npm_package(OPENCODEX)
            && let Some(npm) = cand.npm.as_ref()
        {
            return npm_kind("OpenCodex", cand, npm, package);
        }
        let norm = normalized(&cand.real);
        if extension_of(Path::new(&cand.command)) == "exe" && !norm.contains("/node_modules/") {
            let user_standalone = norm.ends_with("/.local/bin/ocx.exe")
                || norm.contains("/.opencodex/")
                || norm.ends_with("/opencodex/bin/ocx.exe")
                || norm.contains("/programs/opencodex/");
            let system_standalone = norm.contains("/program files/opencodex/")
                || norm.contains("/program files (x86)/opencodex/");
            if user_standalone || system_standalone {
                match cand.writable {
                    Some(false) => {
                        return InstallKind::Refused(format!(
                            "OpenCodex at {} is a standalone install, but this user cannot write its install folder (it belongs to another user or Administrator). Update it as that owner or reinstall it under a folder this user owns.",
                            cand.command
                        ));
                    }
                    None if system_standalone => {
                        return InstallKind::Refused(format!(
                            "OpenCodex at {} is a standalone install under a system folder, and GOAT could not confirm this user can write it. Update it as its owner or reinstall it under a folder this user owns.",
                            cand.command
                        ));
                    }
                    _ => {
                        return InstallKind::OpenCodexPackage {
                            installer: "native",
                            npm_prefix: None,
                        };
                    }
                }
            }
        }
        return InstallKind::Refused(OPENCODEX_WINDOWS.into());
    }
    if runtime == "cursor" && is_grok_cli_windows(cand) {
        return InstallKind::OtherProgram(format!(
            "agent at {} is Grok's CLI (xAI's installer installs grok and agent), not Cursor Agent.",
            cand.command
        ));
    }
    if let Some(kind) = vite_plus_kind_windows(runtime, name, cand) {
        return kind;
    }
    if let Some(package) = npm_package(runtime)
        && let Some(kind) = bun_kind_windows(name, cand, package)
    {
        return kind;
    }
    // A manager's own layout wins over an npm-shaped one inside it (a pnpm or Volta tree).
    if let Some(reason) = managed_elsewhere(name, &cand.command, &cand.real) {
        return InstallKind::Refused(reason);
    }
    if extension_of(Path::new(&cand.command)) == "ps1" {
        return InstallKind::Refused(format!(
            "PATHEXT lists .PS1 before .CMD here, so {} is what PATH finds for {name}; GOAT does not start PowerShell scripts. Put .PS1 after .CMD in PATHEXT.",
            cand.command
        ));
    }
    if let Some(package) = npm_package(runtime)
        && let Some(npm) = cand.npm.as_ref()
    {
        return npm_kind(name, cand, npm, package);
    }
    let norm = normalized(&cand.real);
    if norm.contains("/node_modules/") {
        return InstallKind::Refused(format!(
            "{name} at {} belongs to a node_modules folder GOAT cannot prove is a global npm install.",
            cand.command
        ));
    }
    let exe = extension_of(Path::new(&cand.command)) == "exe";
    let native = |kind: InstallKind| {
        if exe {
            kind
        } else {
            InstallKind::Refused(format!(
                "{name} at {} updates itself, but GOAT starts only its .exe, never a script launcher.",
                cand.command
            ))
        }
    };
    match runtime {
        // Claude Code's native Windows installer keeps claude.exe in %USERPROFILE%\.local\bin, or
        // links it into its versions folder, and updates it in place (ClaudeMaintenance.ts:28-41:
        // the native install runs `claude update`).
        "claude"
            if norm.ends_with("/.local/bin/claude.exe")
                || norm.contains("/.local/share/claude/")
                || norm.contains("/claude/versions/") =>
        {
            native(InstallKind::native(&["update"]))
        }
        // OpenAI's standalone installer (install.ps1): releases in
        // %CODEX_HOME%\packages\standalone\releases, the visible bin a junction into them; `codex
        // update` updates the install its CODEX_HOME names (CodexDriver.ts:96-108).
        "codex" if norm.contains("/packages/standalone/") => {
            let home = norm
                .find("/packages/standalone/")
                .map(|end| cand.real[..end].to_owned())
                .filter(|home| !home.is_empty());
            native(InstallKind::SelfUpdating {
                args: &["update"],
                codex_home: home,
            })
        }
        // Google's installer (antigravity.google/cli/install.ps1): %LOCALAPPDATA%\agy\bin\agy.exe.
        "agy" if norm.ends_with("/agy/bin/agy.exe") => native(InstallKind::native(&["update"])),
        // OpenCode's own installer keeps its binary in ~/.opencode/bin (driver.ts:133-140).
        "opencode" if norm.contains("/.opencode/bin/") => {
            native(InstallKind::native(&["upgrade", "--method", "curl"]))
        }
        "grok" if norm.contains("/.grok/") => native(InstallKind::native(&["update"])),
        "omo" if norm.ends_with("/.local/bin/omo.exe") => native(InstallKind::native(&["update"])),
        // Cursor's Windows installer keeps the agent in %LOCALAPPDATA%\cursor-agent behind .cmd
        // launchers, which GOAT does not start (no shell); the agent updates itself there.
        "cursor" if norm.contains("/cursor-agent/") => InstallKind::Refused(format!(
            "Cursor Agent at {} updates itself on Windows: run agent update on that machine.",
            cand.command
        )),
        _ => InstallKind::Refused(format!(
            "GOAT cannot tell how {name} at {} was installed, so it will not update it.",
            cand.command
        )),
    }
}
