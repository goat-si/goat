use super::*;

fn file(path: &Path, text: &str) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    path.to_path_buf()
}

#[test]
fn a_command_names_its_scripts_in_every_usual_way() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let hook = file(&home.join("bin/my hook.sh"), "");
    let tool = file(&home.join("bin/tool"), "");
    let full = tool.to_str().unwrap();
    for command in [
        "bash '$HOME/bin/my hook.sh' --fast",
        "~/bin/my\\ hook.sh;true",
        "A=1 sh -c \"${HOME}/bin/my hook.sh\"",
        "node --require=\"$HOME/bin/my hook.sh\"",
    ] {
        // A shell leaves the first one alone. Reading more than it does no harm.
        assert_eq!(
            files_in_commands([command], Some(home)),
            std::slice::from_ref(&hook),
            "{command}"
        );
    }
    assert_eq!(
        files_in_commands([full, "~/bin/tool"], Some(home)),
        std::slice::from_ref(&tool)
    );
    for command in [
        "tool",
        "./bin/tool",
        "~/bin",
        "~/bin/missing",
        "$OTHER/bin/tool",
        "~other/tool",
    ] {
        assert!(
            files_in_commands([command], Some(home)).is_empty(),
            "{command}"
        );
    }
    assert!(files_in_commands(["~/bin/tool"], None).is_empty());
}

#[test]
fn only_settings_that_run_something_are_read() {
    let settings = serde_json::json!({
        "permissions": {"allow": ["Read(/work/notes)"]},
        "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "a"}]}]},
        "projects": {"/work": {"mcpServers": {"x": {"command": "b", "args": ["c"]}}}},
    });
    let mut texts = texts_below(&settings, &["hooks", "mcpServers"]);
    texts.sort_unstable();
    assert_eq!(texts, ["a", "b", "c", "command"]);
}

#[test]
fn what_startup_files_load_is_followed() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let own = |name: &str, text: &str| file(&home.join(name), text);
    let start = own(
        ".zshrc",
        r#"# source ~/old.sh
export ZSH="$HOME/.oh-my-zsh"
NVM_DIR=$HOME/.nvm
[ -s "$NVM_DIR/nvm.sh" ] && \. "$NVM_DIR/nvm.sh"
source $ZSH/oh-my-zsh.sh
if [ -f ~/.aliases ]; then . ~/.aliases; fi
source "$(brew --prefix)/other.sh"
"#,
    );
    own("old.sh", "");
    let expected = [
        own(".aliases", "source ~/.more\nsource ~/.zshrc"),
        own(".more", "source ~/.aliases"),
        own(".nvm/nvm.sh", ""),
        own(".oh-my-zsh/oh-my-zsh.sh", "source $ZSH/$name"),
        home.join(".oh-my-zsh/lib"),
        home.join(".oh-my-zsh/custom"),
    ];
    std::fs::create_dir_all(home.join(".oh-my-zsh/lib")).unwrap();
    std::fs::create_dir_all(home.join(".oh-my-zsh/custom")).unwrap();
    std::fs::create_dir_all(home.join(".oh-my-zsh/cache")).unwrap();
    let mut found = loaded_by_shells(&[start], home);
    found.sort();
    let mut expected = expected.to_vec();
    expected.sort();
    assert_eq!(found, expected);
}
