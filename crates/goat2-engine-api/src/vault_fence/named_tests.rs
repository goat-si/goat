use serde_json::json;

use super::*;

fn file(path: &Path, text: &str) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    path.to_path_buf()
}

/// The files that `settings` name below `hooks`, `servers` and `notify`, from `home` on.
fn named(home: &Path, settings: serde_json::Value) -> Vec<String> {
    let found = files_in_settings(
        &[settings],
        &["hooks", "servers", "notify"],
        Some(home),
        &[],
    );
    assert!(!found.is_cut);
    let of_home = |path: &PathBuf| path.strip_prefix(home).unwrap().display().to_string();
    found.files.iter().map(of_home).collect()
}

fn in_hook(home: &Path, command: &str) -> Vec<String> {
    named(
        home,
        json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": command}]}]}}),
    )
}

#[test]
fn a_hook_names_its_scripts_in_every_usual_way() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    file(&home.join("bin/my hook.sh"), "");
    file(&home.join("bin/tool"), "");
    for command in [
        "bash '$HOME/bin/my hook.sh' --fast",
        r"~/bin/my\ hook.sh;true",
        r#"A=1 sh -c "${HOME}/bin/my hook.sh""#,
        r#"node --require="$HOME/bin/my hook.sh""#,
        r#"D="$HOME/bin/my hook.sh"; "$D""#,
        r#""${TOOLS:-$HOME/bin}/my hook.sh""#,
    ] {
        // A shell leaves the first one alone. Reading more than it does no harm.
        assert_eq!(in_hook(home, command), ["bin/my hook.sh"], "{command}");
    }
    for command in [
        "sh -c 'sleep 1; ~/bin/tool --fast'",
        "cd ~/bin && ./tool",
        "~/bin/tool >> ~/hooks.txt 2>&1",
        "~/bin/tool &> ~/hooks.txt",
        "~/bin/tool ~/hooks.log",
        // Quotes alone, without anything that splits the text.
        r#""$HOME/bin/tool""#,
        r#""$HOME"/bin/tool"#,
        "~/'bin'/tool",
        r#"bash -c '"$HOME/bin/tool"'"#,
        "D=~/bin; $D/tool",
        "HOME=/tmp sh ~/bin/tool",
        "node -r$HOME/bin/tool",
        "node --import file://$HOME/bin/tool",
    ] {
        assert_eq!(in_hook(home, command), ["bin/tool"], "{command}");
    }
    for command in [
        "tool",
        "./bin/tool",
        "~/bin",
        "$OTHER/bin/tool",
        "~other/tool",
    ] {
        assert!(in_hook(home, command).is_empty(), "{command}");
    }
    let unknown = json!({"hooks": "~/bin/tool"});
    assert!(
        files_in_settings(&[unknown], &["hooks"], None, &[])
            .files
            .is_empty()
    );
}

#[test]
fn a_script_that_is_missing_counts_because_an_agent_could_make_it() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    file(&home.join("bin/tool"), "");
    assert_eq!(in_hook(home, "[ -x ~/bin/new ] && ~/bin/new"), ["bin/new"]);
    assert_eq!(in_hook(home, "cd ~/bin && ./new.sh"), ["bin/new.sh"]);
}

/// A policy cannot name such a path, and whoever puts a link in the place of the folder decides where it leads.
#[test]
fn a_path_that_climbs_is_resolved_and_its_folder_stays_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let home = &dir.path().canonicalize().unwrap();
    file(&home.join("server/index.js"), "");
    std::fs::create_dir_all(home.join("app/config")).unwrap();
    let kept = |folder: &str| format!("{folder}/{KEEPS_ITS_FOLDER}");
    let found = in_hook(home, "node ~/app/config/../../server/index.js");
    assert_eq!(
        found,
        [kept("app"), kept("app/config"), "server/index.js".into()]
    );
    let app = home.join("app").display().to_string();
    let server = json!({"command": "node", "args": ["../server/index.js"], "cwd": app});
    let found = named(home, json!({"servers": {"a": server}}));
    assert_eq!(found, [kept("app"), "server/index.js".into()]);
    // Nothing is reached before somebody makes the first folder.
    assert_eq!(in_hook(home, "~/new/../x.sh"), ["new"]);
    let start = file(
        &home.join(".zshrc"),
        "source ~/app/../shared.zsh
",
    );
    let loaded = loaded_by_shells(&[start], home).files;
    assert_eq!(loaded, [home.join(kept("app")), home.join("shared.zsh")]);
}

#[test]
fn arguments_are_whole_words_and_belong_to_the_folder_of_their_command() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let at = |name: &str| home.join(name).display().to_string();
    for name in ["App Support/server.js", "mcp/weather/weather.py", "mcp/run"] {
        file(&home.join(name), "");
    }
    let server = |command: &str, args: &[String], cwd: Option<String>| {
        named(
            home,
            json!({"servers": {"a": {"command": command, "args": args, "cwd": cwd}}}),
        )
    };
    let spaced = at("App Support/server.js");
    assert_eq!(
        server("node", std::slice::from_ref(&spaced), None),
        ["App Support/server.js"]
    );
    assert_eq!(server(&spaced, &[], None), ["App Support/server.js"]);
    assert_eq!(
        named(home, json!({"notify": ["node", spaced]})),
        ["App Support/server.js"]
    );
    let missing = at("App Support/new server.js");
    // It could be a command with an argument too, so both count.
    assert_eq!(
        server("node", &[missing], None),
        ["App", "App Support/new server.js"]
    );
    let words = [
        "--directory".into(),
        at("mcp/weather"),
        "run".into(),
        "weather.py".into(),
    ];
    assert_eq!(server("uv", &words, None), ["mcp/weather/weather.py"]);
    let own = ["weather.py".to_owned()];
    assert_eq!(
        server("python3", &own, Some(at("mcp/weather"))),
        ["mcp/weather/weather.py"]
    );
    assert_eq!(server("./run", &[], Some(at("mcp"))), ["mcp/run"]);
    let own = ["server.js", "my server.js"].map(|name| format!("App Support/{name}"));
    file(&home.join(&own[1]), "");
    // The second word alone is a script too.
    let found = server("node", &["my server.js".into()], Some(at("App Support")));
    assert_eq!(found, [own[1].clone(), own[0].clone()]);
    let inner = ["-c".to_owned(), format!("exec '{}' --fast", at("mcp/run"))];
    assert_eq!(server("sh", &inner, None), ["mcp/run"]);
}

#[test]
fn only_what_runs_something_is_read_and_not_its_data() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let at = |name: &str| file(&home.join(name), "").display().to_string();
    let (tool, loaded, data) = (at("tool"), at("load.js"), at("memory.json"));
    let (notes, database) = (at("notes"), at("work.db"));
    let settings = json!({
        "permissions": {"allow": [notes]},
        "env": {"BASH_ENV": "~/start.sh", "NOTES": notes},
        "projects": {"/work": {"servers": {"x": {
            "command": tool,
            "args": ["--db", database],
            "env": {"NODE_OPTIONS": format!("--require {loaded}"), "MEMORY_FILE_PATH": data},
        }}}},
    });
    assert_eq!(named(home, settings), ["load.js", "start.sh", "tool"]);
    // A program may have any name.
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(home.join("work.db"), PermissionsExt::from_mode(0o700)).unwrap();
    assert_eq!(in_hook(home, "~/work.db"), ["work.db"]);
}

#[test]
fn more_scripts_than_a_policy_holds_are_not_left_out_in_silence() {
    let names =
        |count: usize| -> Vec<String> { (0..count).map(|at| format!("/new/{at}")).collect() };
    let ask = |count| files_in_settings(&[json!({"hooks": names(count)})], &["hooks"], None, &[]);
    assert!(!ask(MOST_FILES).is_cut);
    let more = ask(MOST_FILES + 1);
    assert!(more.is_cut && more.files.len() == MOST_FILES);
    // What stays as it is anyway needs no place.
    let settings = [json!({"hooks": names(MOST_FILES + 1)})];
    let closed = files_in_settings(&settings, &["hooks"], None, &["/new".into()]);
    assert_eq!(closed, NamedFiles::default());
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
[[ ! -f ~/.missing.zsh ]] || source ~/.missing.zsh
source "$(brew --prefix)/other.sh"
"#,
    );
    own("old.sh", "");
    let expected = [
        own(".aliases", "source ~/.more\nsource ~/.zshrc"),
        own(".more", "source ~/.aliases"),
        home.join(".missing.zsh"),
        own(".nvm/nvm.sh", ""),
        own(".oh-my-zsh/oh-my-zsh.sh", "source $ZSH/$name"),
        // Also those that are not there yet.
        home.join(".oh-my-zsh/lib"),
        home.join(".oh-my-zsh/plugins"),
        home.join(".oh-my-zsh/themes"),
        home.join(".oh-my-zsh/custom"),
        home.join(".oh-my-zsh/tools"),
    ];
    let mut found = loaded_by_shells(&[start], home).files;
    found.sort();
    let mut expected = expected.to_vec();
    expected.sort();
    assert_eq!(found, expected);
}

/// What is found is written down and compared later, so no part of a key may be in it.
#[test]
fn a_key_in_a_command_is_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let at = |name: &str| file(&home.join(name), "").display().to_string();
    let (tool, script) = (at("tool"), at("get-token.sh"));
    let server = |args: &[&str]| {
        named(
            home,
            json!({"servers": {"a": {"command": tool, "args": args}}}),
        )
    };
    for args in [
        &["--api-key", "/key+one/abc="][..],
        &["--api-key=/key+one/abc="],
        &["--api_key=ab/key+one"],
        &["--data=ab/key+one"],
        &["--token", "/key+one/x", "--fast"],
        &["-H", "Authorization: Bearer /key+one/x"],
        &["--header=X-Api-Key: /key+one/x"],
        &["-HAuthorization:/key+one/x"],
        &["API_TOKEN=/key+one/x"],
        &["-c", "API_TOKEN=/key+one/x run --secret '/key+one/y z'"],
        &[
            "-c",
            "curl -H 'Authorization: Basic /key+one/x' https://example.test",
        ],
        &["-c", "export API_TOKEN=/key+one/x; run $API_TOKEN"],
        &["-c", "run --password /key+one/x | tee"],
    ] {
        assert_eq!(server(args), ["tool"], "{args:?}");
    }
    // Its first part can be a folder by chance.
    let key = home.join("lib/ab+cd").display().to_string();
    std::fs::create_dir(home.join("lib")).unwrap();
    let ask = |args: &[&str]| {
        let settings = json!({"servers": {"a": {"command": "node", "args": args}}});
        files_in_settings(&[settings], &["servers"], Some(home), &[])
    };
    // It could be a script as well, and so could these. Then nobody may take the list for complete.
    for args in [
        &["--api-key", key.as_str()][..],
        &[&format!("--token={key}")],
        &["--api-key", "/key/abc"],
        &["-kab/cd"],
        &["-kab/key+one"],
        &["-k/key+one/x"],
    ] {
        let found = ask(args);
        assert!(found.files.is_empty() && found.is_cut, "{args:?} {found:?}");
    }
    // A key is written out, so this is none.
    let of_home = ask(&["--token-file", "~/not/there/c++/yet"]);
    assert_eq!(of_home.files, [home.join("not/there/c++/yet")]);
    assert!(!of_home.is_cut);
    // The same in a command that a shell reads.
    for command in [
        "~/tool --api-key /key+one/abc=",
        "~/tool --api-key '/key+one/a b'",
        "API_TOKEN=/key+one/x ~/tool",
    ] {
        assert_eq!(in_hook(home, command), ["tool"], "{command}");
    }
    for settings in [
        json!({"url": "u", "oauth": {"clientId": "/key+one/x", "clientSecret": "/key+two/x", "scope": "a /key+three/x"}}),
        json!({"url": "u", "headers": {"Authorization": "Bearer /key+one/x"}}),
        json!({"url": "u", "apiKey": "/key+one/x"}),
    ] {
        assert!(named(home, json!({"servers": {"a": settings}})).is_empty());
    }
    // What is there is a file, whatever its option is called, and what follows the value counts as before.
    assert_eq!(
        server(&["--token-command", &script]),
        ["get-token.sh", "tool"]
    );
    let missing = home.join("new.js").display().to_string();
    assert_eq!(server(&["--token", "abc", &missing]), ["new.js", "tool"]);
    assert_eq!(server(&["--token=abc", &missing]), ["new.js", "tool"]);
    assert_eq!(server(&["--password-stdin=", &missing]), ["new.js", "tool"]);
    // It can be missing too.
    let missing_command = home.join("new/get").display().to_string();
    std::fs::create_dir(home.join("new")).unwrap();
    for command in [missing.as_str(), &missing_command] {
        let found = server(&["--token-command", command]);
        assert_eq!(found.len(), 2, "{command}: {found:?}");
    }
    // A server or a hook can have such a name.
    let called =
        json!({"servers": {"oauth": {"command": missing}, "token": {"command": ["sh", missing]}}});
    assert_eq!(named(home, called), ["new.js"]);
}

#[test]
fn a_value_that_an_option_brings_with_it_is_still_a_script() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    file(&home.join("lib/there.so"), "");
    for (command, found) in [
        // Without the name of a key nothing is one, whatever it looks like.
        ("$HOME/new/c++/run", "new/c++/run"),
        ("java -javaagent:$HOME/new.jar", "new.jar"),
        ("node -r$HOME/new.js", "new.js"),
        ("tool -I$HOME/new", "new"),
        ("tool -preload$HOME/lib/there.so", "lib/there.so"),
        ("tool --preload=$HOME/new.so", "new.so"),
    ] {
        assert_eq!(in_hook(home, command), [found], "{command}");
    }
    let plain = home.join("new/c++/run").display().to_string();
    assert_eq!(in_hook(home, &plain), ["new/c++/run"]);
}
