use super::policy::{self, Features, Size};

#[test]
fn sizes() {
    assert_eq!(Size::parse("80%"), Ok(Size::Permyriad(8000)));
    assert_eq!(Size::parse("100%"), Ok(Size::Permyriad(10_000)));
    assert_eq!(Size::parse("16G"), Ok(Size::Bytes(16 << 30)));
    assert_eq!(Size::parse("512m"), Ok(Size::Bytes(512 << 20)));
    assert_eq!(Size::parse("4096"), Ok(Size::Bytes(4096)));
    for bad in [
        "0",
        "0%",
        "101%",
        "-1G",
        "1.5G",
        "G",
        "",
        "%",
        "99999999999999999999T",
        "8 G",
    ] {
        assert!(Size::parse(bad).is_err(), "{bad:?}");
    }
    assert_eq!(
        Size::Permyriad(10_000).property("MemoryMax"),
        [
            "MemoryMaxScale".to_owned(),
            "u".to_owned(),
            u32::MAX.to_string()
        ]
    );
    assert_eq!(
        Size::Bytes(1024).property("MemoryHigh"),
        ["MemoryHigh".to_owned(), "t".to_owned(), "1024".to_owned()]
    );
}

#[test]
fn settings() {
    let default = policy::config(None, None).unwrap().unwrap();
    assert_eq!(default.max_text, "80%");
    assert_eq!(default.high.as_ref().map(|(_, t)| t.as_str()), Some("70%"));
    // An explicit maximum brings no default throttle.
    let explicit = policy::config(Some("16G"), None).unwrap().unwrap();
    assert_eq!(explicit.max, Size::Bytes(16 << 30));
    assert_eq!(explicit.high, None);
    let both = policy::config(Some("16G"), Some("12G")).unwrap().unwrap();
    assert_eq!(both.high.map(|(s, _)| s), Some(Size::Bytes(12 << 30)));
    assert_eq!(
        policy::config(None, Some("off")).unwrap().unwrap().high,
        None
    );
    assert_eq!(policy::config(Some("off"), None), Ok(None));
    assert_eq!(policy::config(Some(" OFF "), Some("9G")), Ok(None));
    assert_eq!(
        policy::config(Some(""), None).unwrap().unwrap().max_text,
        "80%"
    );
    assert!(
        policy::config(Some("lots"), None)
            .unwrap_err()
            .contains("GOAT2_AGENT_MEMORY_MAX")
    );
    assert!(
        policy::config(None, Some("x"))
            .unwrap_err()
            .contains("GOAT2_AGENT_MEMORY_HIGH")
    );
    // A budget no agent can start in (a byte count meant as megabytes, a throttle of a few
    // kilobytes) is refused with the floor named, never applied.
    for (max, high, var) in [
        (Some("512"), None, "GOAT2_AGENT_MEMORY_MAX"),
        (Some("63M"), None, "GOAT2_AGENT_MEMORY_MAX"),
        (Some("16G"), Some("4K"), "GOAT2_AGENT_MEMORY_HIGH"),
    ] {
        let err = policy::config(max, high).unwrap_err();
        assert!(
            err.contains(var) && err.contains("64M"),
            "{max:?}/{high:?}: {err}"
        );
    }
    let floor = policy::config(Some("64M"), Some("64m")).unwrap().unwrap();
    assert_eq!(floor.max, Size::Bytes(64 << 20));
    assert_eq!(floor.high.map(|(s, _)| s), Some(Size::Bytes(64 << 20)));
    assert_eq!(
        policy::config(Some("1%"), None).unwrap().unwrap().max,
        Size::Permyriad(100)
    );
}

#[test]
fn cgroup_paths() {
    let text = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/goat2-host.service\n";
    let path = policy::cgroup_path(text).unwrap();
    assert_eq!(
        policy::own_user_service(path, 1000).as_deref(),
        Some("goat2-host.service")
    );
    // Another user's manager, the system manager, a session and a scope are never bound.
    assert_eq!(policy::own_user_service(path, 1001), None);
    assert_eq!(
        policy::own_user_service("/system.slice/goat2.service", 1000),
        None
    );
    assert_eq!(
        policy::own_user_service("/user.slice/user-1000.slice/session-3.scope", 1000),
        None
    );
    assert_eq!(
        policy::own_user_service(
            "/user.slice/user-1000.slice/user@1000.service/app.slice/run-r1.scope",
            1000
        ),
        None
    );
    assert_eq!(
        policy::own_user_service(
            "/user.slice/user-1000.slice/user@1000.service/app.slice/x.service/sub",
            1000
        ),
        None
    );
    assert_eq!(policy::cgroup_path("1:name=systemd:/x\n"), None);
    assert!(policy::inside_agent_scope(
        "/user.slice/user-1000.slice/user@1000.service/app.slice/goat2-agent-1-2-0.scope"
    ));
    assert!(policy::inside_agent_scope(
        "/user.slice/user-1000.slice/user@1000.service/app.slice/goat2-tool-1-2-0.scope/sub"
    ));
    assert!(!policy::inside_agent_scope(path));
    assert!(!policy::inside_agent_scope(
        "/app.slice/goat2-tool-1-2-0.service"
    ));
}

#[test]
fn systemd_call_arguments() {
    let config = policy::config(None, None).unwrap().unwrap();
    let unit = policy::unit_name(10, 20, 3);
    assert_eq!(unit, "goat2-agent-10-20-3.scope");
    let args = policy::start_args(
        &unit,
        20,
        &config,
        Some("goat2-host.service"),
        Features::ALL,
    );
    let scale = |permyriad: u64| (permyriad * u64::from(u32::MAX) / 10_000).to_string();
    let expected: Vec<String> = [
        "StartTransientUnit",
        "ssa(sv)a(sa(sv))",
        "goat2-agent-10-20-3.scope",
        "fail",
        "11",
        "PIDs",
        "au",
        "1",
        "20",
        "MemoryMaxScale",
        "u",
        &scale(8000),
        "MemoryHighScale",
        "u",
        &scale(7000),
        "Delegate",
        "b",
        "true",
        "CollectMode",
        "s",
        "inactive-or-failed",
        "Description",
        "s",
        "GOAT agent memory limit",
        "TimeoutStopUSec",
        "t",
        "5000000",
        "OOMPolicy",
        "s",
        "continue",
        "ManagedOOMPreference",
        "s",
        "avoid",
        "BindsTo",
        "as",
        "1",
        "goat2-host.service",
        "Before",
        "as",
        "1",
        "goat2-host.service",
        "0",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(args, expected);
    let unbound = policy::start_args(
        &unit,
        20,
        &policy::config(Some("1G"), None).unwrap().unwrap(),
        None,
        Features {
            oom_policy: false,
            managed_oom_preference: false,
        },
    );
    assert_eq!(unbound[4], "6");
    assert!(
        !unbound
            .iter()
            .any(|a| a == "OOMPolicy" || a == "ManagedOOMPreference")
    );
    assert!(
        unbound
            .windows(3)
            .any(|w| w == ["MemoryMax", "t", "1073741824"])
    );
    assert!(
        !unbound
            .iter()
            .any(|a| a == "BindsTo" || a == "MemoryHighScale")
    );
    assert_eq!(
        policy::attach_args(&unit, &[5, 6]),
        [
            "AttachProcessesToUnit",
            "ssau",
            "goat2-agent-10-20-3.scope",
            "",
            "2",
            "5",
            "6"
        ]
    );
    assert_eq!(
        policy::stop_args(&unit),
        ["StopUnit", "ss", "goat2-agent-10-20-3.scope", "replace"]
    );
    assert_eq!(
        policy::list_args(),
        [
            "ListUnitsByPatterns",
            "asas",
            "0",
            "2",
            "goat2-agent-*.scope",
            "goat2-tool-*.scope"
        ]
    );
}

#[test]
fn listed_units_and_their_hosts() {
    let json = r#"{"type":"a(ssssssouso)","data":[[["goat2-agent-77-80-0.scope","GOAT agent memory limit","loaded","active","running","","/o",0,"","/"],["goat2-tool-78-81-4.scope","GOAT tool memory limit","loaded","active","running","","/o",0,"","/"],["other.scope","x","loaded","active","running","","/o",0,"","/"]]]}"#;
    assert_eq!(
        policy::listed_units(json),
        ["goat2-agent-77-80-0.scope", "goat2-tool-78-81-4.scope"]
    );
    assert_eq!(policy::unit_host_pid("goat2-tool-78-81-4.scope"), Some(78));
    assert!(policy::listed_units("not json").is_empty());
    assert_eq!(policy::unit_host_pid("goat2-agent-77-80-0.scope"), Some(77));
    assert_eq!(policy::unit_host_pid("goat2-agent-x-80-0.scope"), None);
    assert_eq!(policy::unit_host_pid("run-r1.scope"), None);
}

#[test]
fn process_tree() {
    // root 10: child 11 (its own session after setsid), grandchild 12, group member 13
    // (parent gone, reparented to 1), unrelated 20.
    let rows = [
        (10, 5, 10),
        (11, 10, 11),
        (12, 11, 11),
        (13, 1, 10),
        (20, 1, 20),
    ];
    assert_eq!(policy::descendants(10, &rows), [11, 12, 13]);
    assert!(policy::descendants(20, &rows).is_empty());
    // In the scope of agent 10 of host 5: 14 left its tree and has a child, 16 was started by the host.
    let more = [(5, 1, 5), (14, 1, 14), (15, 14, 14), (16, 5, 16)];
    let (members, rows) = ([10, 11, 12, 13, 14, 15, 16], [&rows[..], &more].concat());
    assert_eq!(policy::detached(10, 5, &members, &rows), [14, 15]);
    let inner = "/user.slice/app.slice/goat2-agent-5-10-3.scope/inner";
    let made = Some("goat2-agent-5-10-3.scope");
    assert_eq!(policy::scope_of(inner, 5, 10), made);
    assert_eq!(policy::scope_of(inner, 5, 1), None);
    assert_eq!(policy::scope_of(inner, 6, 10), None);
    assert_eq!(
        policy::stat_parent_group("42 (a) b) c) S 7 40 40 0"),
        Some((7, 40))
    );
    assert_eq!(policy::stat_parent_group("42 (sleep) S 1"), None);
    let stat = "42 (a b) S 1 42 42 0 -1 4194304 1 2 3 4 5 6 7 8 20 0 1 0 987654 10 20";
    assert_eq!(policy::stat_start_time(stat), Some(987654));
    assert_eq!(policy::stat_start_time("42 (a) S 1 2"), None);
    assert!(!policy::stat_ended(stat));
    assert!(policy::stat_ended("42 (a) Z) Z 1 42 42 0"));
    assert_eq!(policy::backoff(0).as_secs(), 30);
    assert_eq!(policy::backoff(1).as_secs(), 60);
    assert_eq!(policy::backoff(6).as_secs(), 1800);
    assert_eq!(policy::backoff(40).as_secs(), 1800);
    assert_eq!(
        policy::short_reason("\n  Call failed: Access denied\nmore"),
        "Call failed: Access denied"
    );
}

/// One command's scope: its own limits, bound to the agent's scope, no preference for systemd-oomd.
#[test]
fn tool_scope_arguments() {
    let agent_config = policy::config(None, None).unwrap().unwrap();
    let tool = policy::tool_config(Some("2G"), Some("1G"), &agent_config, None)
        .unwrap()
        .unwrap();
    let unit = policy::tool_unit_name(10, 30, 4);
    assert_eq!(unit, "goat2-tool-10-30-4.scope");
    let agent = "goat2-agent-10-20-3.scope";
    let args = policy::tool_start_args(&unit, 30, &tool, Some(agent), None, Features::ALL);
    let expected = [
        "StartTransientUnit",
        "ssa(sv)a(sa(sv))",
        "goat2-tool-10-30-4.scope",
        "fail",
        "10",
        "PIDs",
        "au",
        "1",
        "30",
        "MemoryMax",
        "t",
        "2147483648",
        "MemoryHigh",
        "t",
        "1073741824",
        "Delegate",
        "b",
        "true",
        "CollectMode",
        "s",
        "inactive-or-failed",
        "Description",
        "s",
        "GOAT tool memory limit",
        "TimeoutStopUSec",
        "t",
        "5000000",
        "OOMPolicy",
        "s",
        "continue",
        "BindsTo",
        "as",
        "1",
        agent,
        "PartOf",
        "as",
        "1",
        agent,
        "0",
    ];
    assert_eq!(args, expected);

    // With a host service: still bound to the agent, and not stopped before the host has drained.
    let host = Some("goat2-host.service");
    let served = policy::tool_start_args(&unit, 30, &tool, Some(agent), host, Features::ALL);
    let has = |args: &[String], name: &str, value: &str| {
        args.windows(4).any(|w| w == [name, "as", "1", value])
    };
    assert!(has(&served, "BindsTo", agent) && has(&served, "PartOf", agent));
    assert!(has(&served, "Before", "goat2-host.service"));
    assert!(!has(&served, "BindsTo", "goat2-host.service"));
    // Without the agent's scope the command still ends with the host service.
    let alone = policy::tool_start_args(&unit, 30, &tool, None, host, Features::ALL);
    assert!(has(&alone, "BindsTo", "goat2-host.service"));
    assert!(has(&alone, "Before", "goat2-host.service"));
    assert!(!alone.iter().any(|a| a == "PartOf"));
}

#[test]
fn tool_settings() {
    const GIB: u64 = 1 << 30;
    let agent = |max: Option<&str>| policy::config(max, None).unwrap().unwrap();
    let tool_max = |agent_max: Option<&str>, physical: Option<u64>| {
        let config = policy::tool_config(None, None, &agent(agent_max), physical)
            .unwrap()
            .unwrap();
        assert_eq!(config.high, None);
        config.max_text
    };
    // The smaller of the agent's maximum and 60%, compared through the RAM size.
    assert_eq!(tool_max(None, None), "60%");
    assert_eq!(tool_max(Some("50%"), None), "50%");
    assert_eq!(tool_max(Some("16G"), Some(64 * GIB)), "16G");
    assert_eq!(tool_max(Some("16G"), Some(16 * GIB)), "60%");
    assert_eq!(tool_max(Some("16G"), None), "16G");

    let set = |max: Option<&str>, high: Option<&str>| {
        policy::tool_config(max, high, &agent(None), Some(64 * GIB))
    };
    let explicit = set(Some(" 64M "), Some("64M")).unwrap().unwrap();
    assert_eq!(explicit.max, Size::Bytes(64 << 20));
    assert_eq!(explicit.max_text, "64M");
    assert_eq!(explicit.high.map(|(s, _)| s), Some(Size::Bytes(64 << 20)));
    assert_eq!(set(Some("off"), Some("1G")), Ok(None));
    assert_eq!(set(Some(""), Some("off")).unwrap().unwrap().max_text, "60%");
    for (max, high, var) in [
        (Some("lots"), None, "GOAT2_TOOL_MEMORY_MAX"),
        (Some("63M"), None, "GOAT2_TOOL_MEMORY_MAX"),
        (Some("1G"), Some("4K"), "GOAT2_TOOL_MEMORY_HIGH"),
    ] {
        assert!(
            set(max, high).unwrap_err().contains(var),
            "{max:?}/{high:?}"
        );
    }

    let meminfo = "MemTotal:       16309652 kB\nMemFree:  1 kB\n";
    assert_eq!(policy::mem_total(meminfo), Some(16_309_652 * 1024));
    assert_eq!(policy::mem_total("MemFree: 1 kB\n"), None);
}

/// Only the property a manager calls unknown is left out; any other refusal is final.
#[test]
fn a_refused_property_is_left_out() {
    let unknown = |name: &str| {
        format!("systemd refused: Call failed: Cannot set property {name}, or unknown property.")
    };
    let fewer = Features::ALL
        .without_refused(&unknown("OOMPolicy"))
        .unwrap();
    assert_eq!(
        fewer,
        Features {
            oom_policy: false,
            managed_oom_preference: true
        }
    );
    assert_eq!(fewer.without_refused(&unknown("OOMPolicy")), None);
    let none = fewer
        .without_refused(&unknown("ManagedOOMPreference"))
        .unwrap();
    assert!(!none.oom_policy && !none.managed_oom_preference);
    assert_eq!(Features::ALL.without_refused(&unknown("MemoryMax")), None);
    assert_eq!(
        Features::ALL.without_refused("systemd refused: Call failed: Invalid OOMPolicy setting: x"),
        None
    );
}
