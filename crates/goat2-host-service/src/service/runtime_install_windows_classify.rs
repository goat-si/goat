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
        return InstallKind::Refused(OPENCODEX_WINDOWS.into());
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
        "cursor" if norm.contains("/.grok/") => InstallKind::OtherProgram(format!(
            "agent at {} is Grok's CLI (xAI's installer installs grok and agent), not Cursor Agent.",
            cand.command
        )),
        "grok" if norm.contains("/.grok/") => InstallKind::Refused(format!(
            "grok at {} was installed with xAI's installer (x.ai/cli/install.ps1); run that installer again to update it.",
            cand.command
        )),
        "omo" if norm.ends_with("/.local/bin/omo.exe") => InstallKind::Refused(format!(
            "omo at {} was installed with omo's installer (get.omo.dev); run that installer again to update it.",
            cand.command
        )),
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
