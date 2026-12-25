//! B-14: a session's skill scope (a bot's `tools.skills`) on Codex. Codex loads every skill it
//! finds; a skill is kept off only by `skills.config` (`{path, enabled = false}`, read when the
//! app-server starts). So a narrowed session is started in three steps: a short-lived app-server
//! of the same launch lists the skills Codex would load ([disallowed_paths]), the session's own
//! app-server starts with those paths off ([config_args]), and before its thread opens it lists them
//! again ([check_scope]): a skill the scope does not allow that is still on refuses the start.

use super::start::{
    SKILLS_EXTRA_ROOTS_SET, SKILLS_EXTRA_ROOTS_TIMEOUT, collect_codex_skill_extra_roots, initialize,
};
use super::*;
use goat2_engine_api::SessionSkills;

/// The skills Codex loads for `spec` on `conn` (after `initialized`): GOAT's extra roots are set
/// first, as the session sets them, then `skills/list` for its folder. `(name, path)` of the
/// enabled ones.
async fn enabled_skills(
    conn: &Connection,
    spec: &SessionSpec,
) -> Result<Vec<(String, String)>, String> {
    let roots = collect_codex_skill_extra_roots(&spec.skills);
    if !roots.is_empty() {
        let params = json!({ "extraRoots": roots });
        let set = conn.request_value(SKILLS_EXTRA_ROOTS_SET, &params);
        match tokio::time::timeout(SKILLS_EXTRA_ROOTS_TIMEOUT, set).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(format!("skills/extraRoots/set: {e}")),
            Err(_) => return Err("skills/extraRoots/set timed out".into()),
        }
    }
    let cwd = spec.engine.cwd.as_str();
    let params = json!({ "cwds": [cwd], "forceReload": true });
    let list = conn.request_value("skills/list", &params);
    let answer = match tokio::time::timeout(SKILLS_EXTRA_ROOTS_TIMEOUT, list).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(e)) => return Err(format!("skills/list: {e}")),
        Err(_) => return Err("skills/list timed out".into()),
    };
    let skills = crate::probe::parse_skills_list(&answer, cwd)?;
    Ok(skills
        .into_iter()
        .filter(|s| s.enabled)
        .map(|s| (s.name, s.path))
        .collect())
}

/// The paths of the enabled skills `skills` does not allow, sorted and unique.
pub(super) fn not_allowed(skills: &SessionSkills, enabled: &[(String, String)]) -> Vec<String> {
    let mut paths: Vec<String> = (enabled.iter())
        .filter(|(name, path)| !skills.allows_listed(name, Path::new(path)))
        .map(|(_, path)| path.clone())
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

/// `-c skills.config=[{path=…,enabled=false},…]` for `paths` (each a TOML basic string: a JSON
/// string is one). Empty when nothing is turned off.
pub(super) fn config_args(paths: &[String]) -> Vec<OsString> {
    if paths.is_empty() {
        return Vec::new();
    }
    let entries: Vec<String> = (paths.iter())
        .map(|path| format!("{{path={},enabled=false}}", Value::String(path.clone())))
        .collect();
    vec![
        "-c".into(),
        format!("skills.config=[{}]", entries.join(",")).into(),
    ]
}

/// Lists, on a short-lived app-server of `launch`, the skills Codex would load for `spec` that its
/// scope does not allow. Any failure refuses the start (the scope cannot be proven). A Codex that
/// ended over a damaged database gets one repair first (crate::state_rebuild).
pub(super) async fn disallowed_paths(
    options: &CodexEngineOptions,
    spec: &SessionSpec,
    launch: &Launch,
) -> Result<Vec<String>, EngineError> {
    let refused = |e: String| {
        EngineError::StartFailed(format!("the bot's skill limits could not be read: {e}"))
    };
    let spawned = std::time::SystemTime::now();
    let listed = match list_once(options, spec, launch).await {
        Err((_, Some(stderr)))
            if crate::state_rebuild::after_failed_start(
                options, spec, launch, &stderr, spawned,
            )
            .await =>
        {
            list_once(options, spec, launch).await
        }
        listed => listed,
    };
    let listed = listed.map_err(|(error, _)| refused(error))?;
    Ok(not_allowed(&spec.skills, &listed))
}

/// The enabled skills of a fresh app-server, or why they could not be read, with its stderr when it
/// ended before it answered `initialize`.
async fn list_once(
    options: &CodexEngineOptions,
    spec: &SessionSpec,
    launch: &Launch,
) -> Result<Vec<(String, String)>, (String, Option<String>)> {
    let mut child = ChildProcess::start(launch)
        .await
        .map_err(|e| (e.to_string(), None))?;
    let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
        child.kill_group();
        return Err(("codex stdio unavailable".into(), None));
    };
    let (conn, inbound) = Connection::start_with(
        stdin,
        stdout,
        options.tap.clone(),
        options.transport.clone(),
    );
    let init = initialize(&conn, options).await;
    let never_started = matches!(init, Err(CallError::Closed));
    let listed = async {
        init.map_err(|e| e.to_string())?;
        conn.notify(methods::INITIALIZED, &Value::Null)
            .map_err(|e| e.to_string())?;
        enabled_skills(&conn, spec).await
    }
    .await;
    conn.close_input();
    let _ = child.terminate_group().await;
    drop(inbound);
    listed.map_err(|error| (error, never_started.then(|| child.stderr_tail())))
}

/// On the session's own app-server, before its thread opens: every enabled skill is one the scope
/// allows. Otherwise the start is refused, naming the skills.
pub(super) async fn check_scope(
    conn: &Connection,
    spec: &SessionSpec,
) -> Result<(), (&'static str, String)> {
    let enabled = (enabled_skills(conn, spec).await).map_err(|e| ("skills/list", e))?;
    let mut left: Vec<&str> = (enabled.iter())
        .filter(|(name, path)| !spec.skills.allows_listed(name, Path::new(path)))
        .map(|(name, _)| name.as_str())
        .collect();
    left.sort_unstable();
    left.dedup();
    if left.is_empty() {
        return Ok(());
    }
    Err((
        "skills/list",
        format!(
            "the bot's skill limits could not be applied: {} stayed on",
            left.join(", ")
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_engine_api::SkillScope;

    fn scope_only(names: &[&str]) -> SkillScope {
        SkillScope::Only(names.iter().map(|n| (*n).to_owned()).collect())
    }

    use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId};
    use goat2_engine_api::McpEndpoint;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn spec(cwd: &str, scope: SkillScope) -> SessionSpec {
        let mut spec = SessionSpec::new(
            ThreadId::from("thr-skill-scope"),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::from("codex"),
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId::from("codex"),
                    model: "gpt-5".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: cwd.into(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-session-token-0123456789".into(),
            },
        );
        spec.skills.skill_scope = scope;
        spec
    }

    /// open_thread against a mock whose `skills/list` answers `skills` (name, enabled); the
    /// methods it saw, and open_thread's result.
    async fn open_with_skills(
        spec: SessionSpec,
        skills: Vec<(&'static str, bool)>,
    ) -> (Vec<String>, Result<String, String>) {
        let (client_out, server_in) = tokio::io::duplex(64 * 1024);
        let (server_out, client_in) = tokio::io::duplex(64 * 1024);
        let (conn, _inbound) =
            Connection::start_with(client_out, client_in, None, TransportConfig::default());
        let cwd = spec.engine.cwd.clone();
        let server = tokio::spawn(async move {
            let mut lines = BufReader::new(server_in).lines();
            let mut writer = server_out;
            let mut seen = Vec::new();
            while let Ok(Some(line)) = lines.next_line().await {
                let frame: Value = serde_json::from_str(&line).unwrap();
                let method = frame["method"].as_str().unwrap_or_default().to_owned();
                seen.push(method.clone());
                let Some(id) = frame.get("id").cloned() else {
                    continue;
                };
                let listed: Vec<Value> = (skills.iter())
                    .map(|(name, on)| json!({"name": name, "path": format!("/s/{name}/SKILL.md"), "enabled": on}))
                    .collect();
                let result = match method.as_str() {
                    "initialize" => json!({ "userAgent": "codex-test" }),
                    "skills/list" => json!({ "data": [{ "cwd": cwd, "skills": listed }] }),
                    "thread/start" => {
                        json!({ "thread": { "id": "codex-thr-1", "status": { "type": "idle" } } })
                    }
                    other => panic!("unexpected method {other}"),
                };
                let reply = json!({ "id": id, "result": result });
                writer
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
            }
            seen
        });
        let opened = open_thread(&conn, &CodexEngineOptions::default(), &spec).await;
        conn.close_input();
        let seen = server.await.unwrap();
        (seen, opened.map(|(id, ..)| id).map_err(|(_, e)| e))
    }

    #[tokio::test]
    async fn a_narrowed_session_opens_only_when_codex_has_just_the_allowed_skills_on() {
        let only_alpha = || spec("/tmp/b14-work", scope_only(&["alpha"]));
        let (seen, refused) =
            open_with_skills(only_alpha(), vec![("alpha", true), ("beta", true)]).await;
        let message = refused.unwrap_err();
        assert!(message.contains("beta stayed on"), "{message}");
        assert!(
            !seen.iter().any(|m| m == "thread/start"),
            "no thread opens: {seen:?}"
        );

        let (seen, opened) =
            open_with_skills(only_alpha(), vec![("alpha", true), ("beta", false)]).await;
        assert_eq!(opened.unwrap(), "codex-thr-1");
        let list = seen.iter().position(|m| m == "skills/list").unwrap();
        let start = seen.iter().position(|m| m == "thread/start").unwrap();
        assert!(list < start, "checked before the thread opens: {seen:?}");

        // An unnarrowed session never asks.
        let (seen, opened) =
            open_with_skills(spec("/tmp/b14-work", SkillScope::All), vec![("beta", true)]).await;
        assert_eq!(opened.unwrap(), "codex-thr-1");
        assert!(!seen.iter().any(|m| m == "skills/list"), "{seen:?}");
    }

    /// Live: the installed `codex` with a scratch home holding two skills. The probe finds the one
    /// the scope does not allow, an app-server started with [config_args] has it off, and one
    /// started without them fails [check_scope]. Run with
    /// `cargo test -p goat2-engine-codex live_codex_keeps_skills_off -- --ignored`.
    #[tokio::test]
    #[ignore = "needs an installed codex"]
    async fn live_codex_keeps_skills_off_by_path_and_proves_it_before_the_thread_opens() {
        let dir = std::env::temp_dir().join(format!("goat2-b14-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let work = dir.join("work");
        for name in ["alpha", "beta"] {
            let skill = home.join("skills").join(name);
            std::fs::create_dir_all(&skill).unwrap();
            let body = format!("---\nname: {name}\ndescription: {name} test skill\n---\n{name}\n");
            std::fs::write(skill.join("SKILL.md"), body).unwrap();
        }
        std::fs::create_dir_all(&work).unwrap();
        let spec = spec(work.to_str().unwrap(), scope_only(&["alpha"]));
        let launch = |extra: Vec<OsString>| {
            let mut launch = Launch::new("codex");
            launch.args = vec!["app-server".into()];
            launch.args.extend(extra);
            launch.cwd = Some(work.clone());
            launch.env_set = vec![("CODEX_HOME".into(), home.clone().into_os_string())];
            launch
        };
        let options = CodexEngineOptions::default();
        let off = disallowed_paths(&options, &spec, &launch(Vec::new()))
            .await
            .unwrap();
        // Codex's own bundled skills (`skills/.system`) are off too: only alpha is allowed.
        assert!(off.iter().any(|p| p.ends_with("/beta/SKILL.md")), "{off:?}");
        assert!(
            !off.iter().any(|p| p.ends_with("/alpha/SKILL.md")),
            "{off:?}"
        );

        for (extra, kept_off) in [(config_args(&off), true), (Vec::new(), false)] {
            let mut child = ChildProcess::spawn(&launch(extra)).unwrap();
            let (stdin, stdout) = (child.take_stdin().unwrap(), child.take_stdout().unwrap());
            let (conn, inbound) =
                Connection::start_with(stdin, stdout, None, TransportConfig::default());
            initialize(&conn, &options).await.unwrap();
            conn.notify(methods::INITIALIZED, &Value::Null).unwrap();
            let checked = check_scope(&conn, &spec).await;
            conn.close_input();
            let _ = child.terminate_group().await;
            drop(inbound);
            match kept_off {
                true => checked.unwrap(),
                false => {
                    let message = checked.unwrap_err().1;
                    assert!(message.contains("beta"), "{message}");
                    assert!(message.ends_with("stayed on"), "{message}");
                    assert!(!message.contains("alpha"), "{message}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_skills_the_scope_does_not_allow_are_turned_off() {
        let scoped = |skill_scope: SkillScope| SessionSkills {
            skill_scope,
            ..Default::default()
        };
        let enabled = [
            ("alpha".to_owned(), "/s/alpha/SKILL.md".to_owned()),
            ("beta".to_owned(), "/s/beta/SKILL.md".to_owned()),
            ("beta".to_owned(), "/t/beta/SKILL.md".to_owned()),
        ];
        assert_eq!(
            not_allowed(&scoped(scope_only(&["alpha"])), &enabled),
            ["/s/beta/SKILL.md", "/t/beta/SKILL.md"]
        );
        let except = SkillScope::Except(["alpha".to_owned()].into());
        assert_eq!(
            not_allowed(&scoped(except), &enabled),
            ["/s/alpha/SKILL.md"]
        );
        assert!(not_allowed(&scoped(SkillScope::All), &enabled).is_empty());
    }

    /// B-14 review round 3: Codex lists a GOAT global skill by its own name, but GOAT knows it as
    /// `goat:<folder>` (and `<folder>`). A limit written either way applies to it, whatever its
    /// frontmatter name says, and a same-named skill outside the GOAT folder keeps its own name.
    #[test]
    fn a_goat_global_skill_is_limited_by_its_goat_name_not_the_name_codex_lists() {
        let tmp = std::env::temp_dir().join(format!("goat2-b14-goat-skill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let goat = tmp.join("skills");
        std::fs::create_dir_all(goat.join("report")).unwrap();
        let goat_path = goat.join("report").join("SKILL.md");
        let enabled = [
            ("daily".to_owned(), goat_path.to_string_lossy().into_owned()),
            ("report".to_owned(), "/w/report/SKILL.md".to_owned()),
        ];
        let goat_off = [goat_path.to_string_lossy().into_owned()];
        let scoped = |skill_scope: SkillScope| SessionSkills {
            skill_scope,
            goat_skills_dir: Some(goat.clone()),
            ..Default::default()
        };
        let set = |n: &str| [n.to_owned()].into_iter().collect();
        for name in ["report", "goat:report"] {
            let off = not_allowed(&scoped(SkillScope::Except(set(name))), &enabled);
            assert!(off.contains(&goat_off[0]), "{name}: {off:?}");
            let off = not_allowed(&scoped(SkillScope::Only(set(name))), &enabled);
            assert!(!off.contains(&goat_off[0]), "{name}: {off:?}");
        }
        // The frontmatter name is not the GOAT skill's identity.
        let off = not_allowed(&scoped(SkillScope::Except(set("daily"))), &enabled);
        assert!(off.is_empty(), "{off:?}");
        let off = not_allowed(&scoped(SkillScope::Only(set("daily"))), &enabled);
        assert!(off.contains(&goat_off[0]), "{off:?}");
        // A workspace skill named `report` is not the GOAT one.
        let off = not_allowed(&scoped(SkillScope::Only(set("goat:report"))), &enabled);
        assert_eq!(off, ["/w/report/SKILL.md"]);
        // B-14 round 5: listed through a link elsewhere, it is still the GOAT skill.
        #[cfg(unix)]
        {
            let alias = tmp.join("home").join("shortcut");
            std::fs::create_dir_all(alias.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(goat.join("report"), &alias).unwrap();
            std::fs::write(&goat_path, "---\nname: daily\n---\n").unwrap();
            let linked = alias.join("SKILL.md").to_string_lossy().into_owned();
            let listed = [("daily".to_owned(), linked.clone())];
            for name in ["report", "goat:report"] {
                let off = not_allowed(&scoped(SkillScope::Except(set(name))), &listed);
                assert_eq!(off, std::slice::from_ref(&linked), "{name}");
            }
            let off = not_allowed(&scoped(SkillScope::Only(set("goat:report"))), &listed);
            assert!(off.is_empty(), "{off:?}");
            // Round 6: a link inside the GOAT root itself is the skill it points to.
            std::os::unix::fs::symlink(goat.join("report"), goat.join("alias")).unwrap();
            let inside = goat.join("alias/SKILL.md").to_string_lossy().into_owned();
            let listed = [("daily".to_owned(), inside.clone())];
            for name in ["report", "goat:report"] {
                let off = not_allowed(&scoped(SkillScope::Except(set(name))), &listed);
                assert_eq!(off, std::slice::from_ref(&inside), "{name}");
            }
            let off = not_allowed(&scoped(SkillScope::Only(set("goat:alias"))), &listed);
            assert_eq!(off, std::slice::from_ref(&inside));
            let off = not_allowed(&scoped(SkillScope::Only(set("goat:report"))), &listed);
            assert!(off.is_empty(), "{off:?}");
        }
        // Without the GOAT folder known, Codex's own name decides (the old rule).
        let plain = SessionSkills {
            skill_scope: SkillScope::Except(set("goat:report")),
            ..Default::default()
        };
        assert!(not_allowed(&plain, &enabled).is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_override_is_one_toml_array_of_disabled_paths() {
        assert!(config_args(&[]).is_empty());
        let args = config_args(&["/a b/SKILL.md".into(), "C:\\x\"y\\SKILL.md".into()]);
        assert_eq!(args[0], "-c");
        assert_eq!(
            args[1],
            r#"skills.config=[{path="/a b/SKILL.md",enabled=false},{path="C:\\x\"y\\SKILL.md",enabled=false}]"#
        );
    }
}
