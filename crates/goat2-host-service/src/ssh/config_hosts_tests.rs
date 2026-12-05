use super::*;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn names(list: &[SshHostEntry]) -> Vec<(&str, SshHostSource)> {
    list.iter().map(|e| (e.target.as_str(), e.source)).collect()
}

#[test]
fn splits_lines_like_openssh_readconf() {
    assert_eq!(
        split_config_line("  Host = alpha \"two words\" beta # comment"),
        Some((
            "host".into(),
            Some(vec!["alpha".into(), "two words".into(), "beta".into()])
        ))
    );
    assert_eq!(
        split_config_line("HostName a#b"),
        Some(("hostname".into(), Some(vec!["a#b".into()])))
    );
    assert_eq!(
        split_config_line("Host \"open"),
        Some(("host".into(), None))
    );
    assert_eq!(split_config_line("# Host commented"), None);
    assert_eq!(split_config_line(""), None);
}

#[test]
fn lists_literal_hosts_through_nested_globbed_includes_and_pen_and_goat_aliases() {
    let home = tempfile::tempdir().unwrap();
    let ssh = home.path().join(".ssh");
    write(
        &ssh.join("config"),
        "Include ~/.ssh/goat2-pen/config\nInclude config.d/*\nInclude goat2-hosts/*.conf\n\
         Host devbox build-* !nope\n  HostName 10.0.0.5\n  ProxyJump bastion\nHost *\n  ServerAliveInterval 15\n\
         Match host x\nHost bastion\n  IdentityFile ~/.ssh/id_ed25519\n  IdentitiesOnly yes\n",
    );
    write(
        &ssh.join("goat2-pen/config"),
        "Host goat2-pen-mini\n  ProxyCommand goat2-pen pipe %n 22\n",
    );
    write(
        &ssh.join("config.d/10-work"),
        "Host work-linux\nInclude config.d/20-*\n",
    );
    write(&ssh.join("config.d/20-win"), "Host win-box\n  Port 2222\n");
    write(&ssh.join("config.d/.hidden"), "Host hidden-host\n");
    write(
        &ssh.join("goat2-hosts/goat2-devbox-1a2b3c4d.conf"),
        "Host goat2-devbox-1a2b3c4d\n  HostKeyAlias goat2-devbox-1a2b3c4d\n",
    );
    write(
        &ssh.join("known_hosts"),
        "devbox ssh-ed25519 AAAA\n10.0.0.9,host9 ssh-ed25519 AAAA\n[jump.example]:2200 ssh-rsa AAAA\n\
         |1|hashed= ssh-ed25519 AAAA\n@cert-authority *.corp ssh-ed25519 AAAA\n*.wild ssh-ed25519 AAAA\n",
    );
    let list = list_ssh_hosts(home.path());
    assert_eq!(
        names(&list),
        vec![
            ("10.0.0.9", SshHostSource::KnownHosts),
            ("bastion", SshHostSource::SshConfig),
            ("devbox", SshHostSource::SshConfig),
            ("goat2-devbox-1a2b3c4d", SshHostSource::Goat),
            ("goat2-pen-mini", SshHostSource::Pen),
            ("host9", SshHostSource::KnownHosts),
            ("jump.example:2200", SshHostSource::KnownHosts),
            ("win-box", SshHostSource::SshConfig),
            ("work-linux", SshHostSource::SshConfig),
        ]
    );
}

#[test]
fn include_cycles_and_missing_files_end_quietly() {
    let home = tempfile::tempdir().unwrap();
    let ssh = home.path().join(".ssh");
    write(
        &ssh.join("config"),
        "Include a\nInclude missing\nHost top\n",
    );
    write(&ssh.join("a"), "Include config\nHost from-a\n");
    assert_eq!(
        names(&list_ssh_hosts(home.path())),
        vec![
            ("from-a", SshHostSource::SshConfig),
            ("top", SshHostSource::SshConfig)
        ]
    );
    let empty = tempfile::tempdir().unwrap();
    assert!(list_ssh_hosts(empty.path()).is_empty());
}

#[test]
fn names_that_could_reach_ssh_as_options_or_split_are_skipped() {
    let home = tempfile::tempdir().unwrap();
    write(
        &home.path().join(".ssh/config"),
        "Host -oProxyCommand=x ok \"has space\" semi;colon\n",
    );
    assert_eq!(
        names(&list_ssh_hosts(home.path())),
        vec![("ok", SshHostSource::SshConfig)]
    );
}

#[test]
fn parses_ssh_g_keys_and_the_known_hosts_name() {
    let r = parse_ssh_g(
        "host devbox\nhostname 10.0.0.5\nport 2222\nuser jun\nhostkeyalias none\nproxyjump bastion\n\
         identityfile ~/.ssh/id_ed25519\nidentityfile ~/.ssh/id_rsa\nidentitiesonly yes\n\
         userknownhostsfile ~/.ssh/known_hosts ~/.ssh/known_hosts2\nstricthostkeychecking ask\n",
    );
    assert_eq!(r.hostname, "10.0.0.5");
    assert_eq!(r.port, 2222);
    assert_eq!(r.user, "jun");
    assert_eq!(r.proxy_jump.as_deref(), Some("bastion"));
    assert_eq!(r.proxy_command, None);
    assert_eq!(r.identity_files.len(), 2);
    assert!(r.identities_only);
    assert_eq!(
        r.user_known_hosts_files,
        vec!["~/.ssh/known_hosts", "~/.ssh/known_hosts2"]
    );
    assert_eq!(r.known_hosts_name(), "[10.0.0.5]:2222");
    let aliased = ResolvedSsh {
        host_key_alias: Some("goat2-x".into()),
        ..r
    };
    assert_eq!(aliased.known_hosts_name(), "goat2-x");
}
