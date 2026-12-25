use super::*;

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

struct Files {
    _dir: tempfile::TempDir,
    script: PathBuf,
    folder: PathBuf,
}

fn files() -> Files {
    let dir = tempfile::tempdir().unwrap();
    let (script, folder) = (dir.path().join("agent.js"), dir.path().join("plugins"));
    std::fs::write(&script, "").unwrap();
    std::fs::create_dir(&folder).unwrap();
    Files {
        _dir: dir,
        script,
        folder,
    }
}

#[test]
fn a_command_names_scripts_and_folders_by_full_path() {
    let Files { script, folder, .. } = &files();
    let (path, dir) = (script.to_str().unwrap(), folder.to_str().unwrap());
    let option = format!("--plugins={dir}");
    let one = |files: &[&PathBuf], folders: &[&PathBuf]| {
        Ok(Named {
            files: files.iter().map(|path| (*path).clone()).collect(),
            folders: folders.iter().map(|path| (*path).clone()).collect(),
        })
    };
    for (command, args, expected) in [
        (
            "omp",
            &["acp", "--approval-mode", "always-ask"][..],
            one(&[], &[]),
        ),
        ("node", &["--no-warnings", path, "acp"], one(&[script], &[])),
        ("/opt/python3.12", &[path, dir], one(&[script], &[folder])),
        (
            "agent",
            &[&option, "--config", path],
            one(&[script], &[folder]),
        ),
        (
            "agent",
            &["--url", "https://example.com/a.js"],
            one(&[], &[]),
        ),
        ("agent", &["--model", "some/model"], one(&[], &[])),
    ] {
        assert_eq!(
            of_command(command, &words(args)),
            expected,
            "{command} {args:?}"
        );
    }
}

#[test]
fn what_agents_could_put_in_the_place_of_an_argument_is_refused() {
    let Files { script, .. } = &files();
    let (path, missing) = (script.to_str().unwrap(), "/nonexistent/agent.js");
    for (command, args, reason) in [
        ("node", &["agent.js"][..], NAMES_A_PROGRAM),
        ("/usr/bin/env", &["node", path], NAMES_A_PROGRAM),
        ("python3", &["-m", "agent"], NAMES_A_PROGRAM),
        ("node", &["--import=tsx"], NAMES_A_PROGRAM),
        ("node", &[path, "./more"], RELATIVE),
        ("agent", &["~/agent.js"], RELATIVE),
        ("agent", &["--entry=server.mjs"], RELATIVE),
        ("agent", &["run.py"], RELATIVE),
        ("agent", &[missing], MISSING),
        ("npx", &["-y", "some-agent"], RUNS_PACKAGES),
        ("/opt/homebrew/bin/uvx", &["some-agent"], RUNS_PACKAGES),
    ] {
        assert_eq!(
            of_command(command, &words(args)),
            Err(reason),
            "{command} {args:?}"
        );
    }
}

#[test]
fn options_for_node_name_modules_by_full_path() {
    let Files { script, .. } = &files();
    let path = script.display();
    for value in [
        format!("--require {path}"),
        format!("-r \"{path}\" --max-old-space-size=4096"),
        format!("--import=file://{path}"),
        format!("--experimental_loader={path}"),
        format!("--openssl-config={path}"),
    ] {
        let named = of_node_options(&value).unwrap();
        assert_eq!(named.files, std::slice::from_ref(script), "{value}");
    }
    for value in [
        "--max-old-space-size=4096 --no-warnings",
        "-r node:fs",
        "--conditions development",
    ] {
        assert_eq!(of_node_options(value), Ok(Named::default()), "{value}");
    }
    for (value, reason) in [
        ("--require ./hook.js", RELATIVE),
        ("--require hook", RELATIVE),
        ("--import=tsx", RELATIVE),
        ("--env-file=.env", RELATIVE),
        ("--require ~/hook", RELATIVE),
        ("--require /nonexistent/hook.js", MISSING),
        ("--require '/tmp/a'", UNCLEAR),
        ("--require", UNCLEAR),
    ] {
        assert_eq!(of_node_options(value), Err(reason), "{value}");
    }
}
