//! The phone's release library is built with LTO. Cargo turns LTO off without a word for a library target that also
//! has the `lib` crate type, as this crate's manifest has for its tests and binding generator, so the build script
//! must ask for one crate type. These tests run the script's own functions with a `cargo` that records its arguments.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh")
}

/// The definition of a top-level shell function.
fn function(source: &str, name: &str) -> String {
    let start = source
        .find(&format!("\n{name}() {{\n"))
        .unwrap_or_else(|| panic!("{name}() is not in the build script"));
    let body = &source[start + 1..];
    let end = body.find("\n}\n").expect("the end of the function") + 3;
    body[..end].to_string()
}

/// Runs `commands` after the script's functions, with a recording cargo: one line per call, with the codegen units
/// the environment asks for.
fn recorded(commands: &str, codegen_units: Option<&str>) -> Vec<String> {
    let source = std::fs::read_to_string(script()).expect("the build script");
    let dir = tempfile::tempdir().expect("a temporary folder");
    let cargo = dir.path().join("cargo");
    std::fs::write(
        &cargo,
        "#!/bin/sh\necho \"units=${CARGO_PROFILE_RELEASE_MOBILE_CODEGEN_UNITS:-profile} $*\"\n",
    )
    .expect("the recording cargo");
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let shell = format!(
        "set -euo pipefail\nrepo_root='{}'\ndie() {{ echo \"$*\" >&2; exit 1; }}\n{}{}cargo_args=()\n{commands}\n",
        dir.path().display(),
        function(&source, "mobile_cargo"),
        function(&source, "read_codegen_units"),
    );
    let mut command = Command::new("bash");
    command
        .arg("-c")
        .arg(shell)
        .env(
            "PATH",
            format!(
                "{}:{}",
                dir.path().display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env_remove("CARGO_PROFILE_RELEASE_MOBILE_CODEGEN_UNITS")
        .env_remove("GOAT_PEN_RS_IOS_CODEGEN_UNITS");
    if let Some(units) = codegen_units {
        command.env("GOAT_PEN_RS_IOS_CODEGEN_UNITS", units);
    }
    let output = command.output().expect("bash");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("UTF-8")
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn every_release_build_asks_for_the_one_crate_type_it_ships() {
    let source = std::fs::read_to_string(script()).expect("the build script");
    let calls: Vec<&str> = source
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("mobile_cargo") && !line.starts_with("mobile_cargo()"))
        .collect();
    let of_type = |kind: &str| {
        calls
            .iter()
            .filter(|call| call.split_whitespace().nth(1) == Some(kind))
            .count()
    };
    // The iOS slices, the macOS slice and check-host link the static library; Android loads the dynamic one.
    assert_eq!(
        (of_type("staticlib"), of_type("cdylib")),
        (3, 1),
        "{calls:?}"
    );
    assert_eq!(calls.len(), 4, "{calls:?}");

    for kind in ["staticlib", "cdylib"] {
        let runs = recorded(
            &format!("cargo_args=(--target some-target)\nmobile_cargo {kind} SOME_ENV=1"),
            None,
        );
        let [run] = runs.as_slice() else {
            panic!("{runs:?}");
        };
        assert!(run.starts_with("units=profile rustc "), "{run}");
        assert!(
            run.contains(&format!(" --lib --crate-type {kind} ")),
            "{run}"
        );
        assert!(
            run.contains(" -p goat2-client-ffi --profile release-mobile "),
            "{run}"
        );
        assert!(run.contains(" --locked "), "{run}");
        assert!(run.ends_with(" --target some-target"), "{run}");
    }
}

#[test]
fn apple_slices_use_the_profiles_single_codegen_unit_unless_a_developer_asks() {
    let build = "read_codegen_units\nmobile_cargo staticlib \"CARGO_PROFILE_RELEASE_MOBILE_CODEGEN_UNITS=$codegen_units\"";
    assert!(recorded(build, None)[0].starts_with("units=1 "));
    assert!(recorded(build, Some("3"))[0].starts_with("units=3 "));
}

#[test]
fn the_release_profile_keeps_lto_and_one_codegen_unit() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml"))
            .expect("the workspace manifest");
    let section = |name: &str| {
        let start = manifest
            .find(&format!("\n[{name}]\n"))
            .expect("the profile");
        let body = &manifest[start + 1..];
        &body[..body[1..].find("\n[").map_or(body.len(), |end| end + 1)]
    };
    let mobile = section("profile.release-mobile");
    assert!(mobile.contains("inherits = \"release\""), "{mobile}");
    assert!(mobile.contains("codegen-units = 1"), "{mobile}");
    assert!(
        !mobile.contains("lto = false") && !mobile.contains("lto = \"off\""),
        "{mobile}"
    );
    assert!(section("profile.release").contains("lto = \"thin\""));
}
