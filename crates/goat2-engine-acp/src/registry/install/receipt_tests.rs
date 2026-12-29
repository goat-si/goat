//! Which receipts are trusted, and what an install says when its lock cannot be opened.

use serde_json::json;

use super::*;

fn installer(dir: &Path) -> Installer {
    Installer {
        cache_dir: dir.join("cache"),
        tools_dir: dir.join("tools"),
        platform: "linux".into(),
        architecture: "x64".into(),
        host_environment: Environment::new(),
        download: Arc::new(HttpsDownload::new().unwrap()),
    }
}

fn agent(distribution: serde_json::Value) -> Agent {
    serde_json::from_value(json!({
        "id": "example-agent", "name": "Example", "version": "1.2.3",
        "description": "d", "distribution": distribution
    }))
    .unwrap()
}

fn command(directory: &Path) -> String {
    std::fs::create_dir_all(directory).unwrap();
    let path = directory.join("example-agent");
    crate::test_script::write_script(&path, "#!/bin/sh\nexit 0\n");
    path.display().to_string()
}

/// A receipt counts only while its command is in the managed bin folder of that agent version: a
/// recorded folder elsewhere, a command in another folder and a command that is gone are each
/// refused, by the install that would reuse it and by the list of managed command folders.
#[tokio::test]
async fn a_receipt_outside_the_managed_folder_is_refused() {
    const SPEC: &str = "example-agent==1.2.3";
    let dir = tempfile::tempdir().unwrap();
    let installer = installer(dir.path());
    let agent = agent(json!({"uvx": {"package": SPEC}}));
    let managed = installer.package_bin_directory(&agent, PackageKind::Uvx);
    let elsewhere = dir.path().join("elsewhere");
    let good = PackageInstallReceipt {
        agent_id: agent.id.clone(),
        agent_version: agent.version.clone(),
        distribution: PackageKind::Uvx,
        package_spec: SPEC.into(),
        manager_path: "/bin/uv".into(),
        bin_directory: managed.display().to_string(),
        executable_path: command(&managed),
        package_root: None,
        package_version: Some("1.2.3".into()),
    };
    let outside = command(&elsewhere);
    let wrong_folder = PackageInstallReceipt {
        bin_directory: elsewhere.display().to_string(),
        executable_path: outside.clone(),
        ..good.clone()
    };
    let wrong_parent = PackageInstallReceipt {
        executable_path: outside,
        ..good.clone()
    };
    let gone = PackageInstallReceipt {
        executable_path: managed.join("gone").display().to_string(),
        ..good.clone()
    };
    for (name, receipt, trusted) in [
        ("good", good, true),
        ("wrong folder", wrong_folder, false),
        ("wrong parent", wrong_parent, false),
        ("gone", gone, false),
    ] {
        installer.write_package_receipt(&receipt).await.unwrap();
        let read = installer
            .read_package_receipt(&agent, PackageKind::Uvx, SPEC, "/bin/uv")
            .await;
        assert_eq!(read, trusted.then_some(receipt), "{name}");
        let listed = installer.managed_binary_directories();
        let expected = if trusted {
            vec![managed.clone()]
        } else {
            vec![]
        };
        assert_eq!(listed, expected, "{name}");
    }
}

/// A file where the lock folder belongs: both kinds of install stop there and name the agent.
#[tokio::test]
async fn an_install_without_its_lock_stops_and_names_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let installer = installer(dir.path());
    std::fs::create_dir_all(installer.registry_directory()).unwrap();
    std::fs::write(installer.registry_directory().join("install-locks"), "").unwrap();
    let agent = agent(json!({
        "uvx": {"package": "example-agent==1.2.3"},
        "binary": {"linux-x86_64": {"archive": "https://example.invalid/a", "cmd": "./agent"}}
    }));
    let tools = dir.path().join("bin");
    std::fs::create_dir_all(&tools).unwrap();
    crate::test_script::write_script(&tools.join("uv"), "#!/bin/sh\nexit 1\n");
    let env = Environment::from([("PATH".to_owned(), tools.display().to_string())]);
    let package = installer
        .ensure_global_package(&agent, PackageKind::Uvx, "example-agent==1.2.3", &env)
        .await
        .unwrap_err();
    let target = agent.distribution.binary.as_ref().unwrap()["linux-x86_64"].clone();
    let binary = installer.install_binary(&agent, &target).await.unwrap_err();
    for error in [package, binary] {
        assert_eq!(error.reason, Reason::InstallFailed);
        assert_eq!(
            error.detail,
            "Could not acquire install lock for ACP Registry agent example-agent."
        );
    }
}
