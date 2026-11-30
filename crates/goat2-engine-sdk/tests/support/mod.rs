//! Shared setup for the helper integration tests.
use std::{path::Path, sync::OnceLock};

/// The OpenCode helper tests load `apps/engine-helper/src/main.ts`, whose
/// OpenCode engines import `@opencode/client` and `@opencode-ai/sdk` from the
/// helper's node_modules. A fresh checkout has none, so install them once with
/// the repository's frozen lockfile, then reuse them: a stamp of the lockfile
/// and the helper manifest skips the install until either changes. A refused
/// disk preflight or a missing pnpm fails the test with the reason; never a skip.
pub fn helper_dependencies() {
    static READY: OnceLock<()> = OnceLock::new();
    READY.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let helper = root.join("apps/engine-helper");
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for input in [root.join("pnpm-lock.yaml"), helper.join("package.json")] {
            std::hash::Hash::hash(
                &std::fs::read(&input)
                    .unwrap_or_else(|error| panic!("read {}: {error}", input.display())),
                &mut hasher,
            );
        }
        let key = format!("{:016x}\n", std::hash::Hasher::finish(&hasher));
        let stamp = helper.join("node_modules/.goat2-test-install");
        let installed = || {
            ["@opencode/client", "@opencode-ai/sdk"]
                .iter()
                .all(|package| helper.join("node_modules").join(package).is_dir())
        };
        if installed() && std::fs::read_to_string(&stamp).ok().as_deref() == Some(key.as_str()) {
            return;
        }
        let preflight = std::process::Command::new(root.join("scripts/disk-preflight.sh"))
            .current_dir(&root)
            .output()
            .expect("run scripts/disk-preflight.sh before installing engine-helper dependencies");
        assert!(
            preflight.status.success(),
            "engine-helper dependencies need installing and scripts/disk-preflight.sh refused the install:\n{}{}",
            String::from_utf8_lossy(&preflight.stdout),
            String::from_utf8_lossy(&preflight.stderr)
        );
        let install = std::process::Command::new("pnpm")
            .current_dir(&root)
            .args([
                "install",
                "--frozen-lockfile",
                "--filter",
                "@goat2/engine-helper...",
                "--config.confirmModulesPurge=false",
            ])
            .output()
            .unwrap_or_else(|error| {
                panic!("engine-helper dependencies need installing and `pnpm` could not start: {error}")
            });
        assert!(
            install.status.success() && installed(),
            "`pnpm install --frozen-lockfile --filter @goat2/engine-helper...` failed:\n{}{}",
            String::from_utf8_lossy(&install.stdout),
            String::from_utf8_lossy(&install.stderr)
        );
        std::fs::write(&stamp, key).expect("write the engine-helper install stamp");
    });
}
