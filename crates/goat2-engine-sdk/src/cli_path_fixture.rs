use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

pub(crate) struct CliPath {
    pub root: PathBuf,
    pub programs: Vec<PathBuf>,
}

impl CliPath {
    pub fn new(name: &str, scripts: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!("sdk-cli-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let mut programs = Vec::new();
        for (i, script) in scripts.iter().enumerate() {
            let dir = root.join(i.to_string());
            fs::create_dir(&dir).unwrap();
            let path = dir.join(name);
            fs::write(&path, script).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            programs.push(path);
        }
        Self { root, programs }
    }

    pub fn env(&self) -> Vec<(String, String)> {
        let path = std::env::join_paths(self.programs.iter().map(|p| p.parent().unwrap())).unwrap();
        vec![
            ("PATH".into(), path.into_string().unwrap()),
            (
                "MARKER".into(),
                self.root.join("marker").to_string_lossy().into_owned(),
            ),
        ]
    }

    pub fn marker(&self) -> String {
        fs::read_to_string(self.root.join("marker")).unwrap()
    }
}

impl Drop for CliPath {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

pub const LOGIN_REQUIRED: &str = r#"#!/bin/sh
if [ "$1" = --version ]; then echo 1.2.3; exit 0; fi
echo login >> "$MARKER"
echo 'authentication required' >&2
exit 1
"#;
pub const BROKEN: &str = "#!/nonexistent/sdk-interpreter\n";
pub const BAD_VERSION: &str = "#!/bin/sh\necho bad-version >> \"$MARKER\"\nexit 2\n";
pub const BAD_RPC: &str = r#"#!/bin/sh
if [ "$1" = --version ]; then echo 0.1.2; exit 0; fi
if [ -n "$GOAT_MCP_BEARER_TOKEN" ]; then echo leaked >> "$MARKER"; fi
for arg do
    if [ "$arg" = --append-system-prompt ]; then echo leaked >> "$MARKER"; fi
done
echo bad-rpc >> "$MARKER"
exit 3
"#;
pub const UNREACHABLE: &str = "#!/bin/sh\necho unexpected >> \"$MARKER\"\nexit 4\n";
