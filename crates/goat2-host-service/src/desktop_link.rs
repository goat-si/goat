//! The goat2 command of the Linux desktop app: apps/desktop/src/cliShim.ts links it from ~/.local/bin to
//! `<app>/resources/bin/goat2`. The server's launchers lead into `versions/` instead, so both are told apart by where the
//! link leads.
use std::path::{Component, Path, PathBuf};

const CLI: &str = "resources/bin/goat2";
/// The app's program, Release and Nightly (scripts/release/linux-desktop-launcher.ts).
const PROGRAMS: [&str; 2] = ["goat2-desktop", "goat2-desktop-nightly"];

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DesktopLink {
    /// It runs the CLI of the app in this folder.
    Live(PathBuf),
    /// It names the CLI of an app that is gone.
    Gone(PathBuf),
}

/// The desktop app folder that `program` (a real path) belongs to.
pub(crate) fn app_of(program: &Path) -> Option<PathBuf> {
    let bin = program.parent()?;
    let app = bin
        .ends_with("resources/bin")
        .then(|| bin.ancestors().nth(2))??;
    PROGRAMS
        .iter()
        .any(|name| app.join(name).is_file())
        .then(|| app.to_path_buf())
}

/// Whose desktop app the link at `path` leads to. None for a file, and for a link to anything else.
pub(crate) fn read(path: &Path) -> Option<DesktopLink> {
    let target = std::fs::read_link(path).ok()?;
    match std::fs::canonicalize(path) {
        Ok(real) if real.ends_with(CLI) => app_of(&real).map(DesktopLink::Live),
        Ok(_) => None,
        // Only a plain absolute path, the way the app writes it. Any other may be a program on a drive that is away.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let plain = target.is_absolute()
                && !target
                    .components()
                    .any(|c| matches!(c, Component::ParentDir));
            (plain && target.ends_with(CLI))
                .then(|| target.ancestors().nth(3).map(Path::to_path_buf))?
                .map(DesktopLink::Gone)
        }
        Err(_) => None,
    }
}
