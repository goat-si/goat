//! Whether goat2-memory's build script stops a native Linux build that would link the prebuilt static ONNX Runtime
//! against a glibc too old for it (goat-si/goat#5544).
//!
//! `semantic-onnx` without `semantic-onnx-dynamic` makes ort-sys 2.0.0-rc.15 download pyke's static
//! `libonnxruntime.a` (ONNX Runtime 1.31.0). That archive calls glibc 2.38's C23 `__isoc23_strtol` family and GCC 13
//! libstdc++'s `basic_string::_M_replace_cold`, so on an older system (Ubuntu 22.04: glibc 2.35, GCC 11) goat2-host
//! compiles its whole crate graph and then fails to link. The build script turns that into one early error naming the
//! feature the Linux release builds with.
//!
//! Limits: the glibc the build script runs on stands in for the link sysroot, so a same-triple build against another
//! sysroot is judged by the host's glibc. cargo-zigbuild's `<triple>.2.28` is one (it strips the suffix before Cargo
//! runs, so `TARGET` equals `HOST`): it can still fail at link on a new host. A custom linker with a newer sysroot is
//! stopped on an old host and builds with `semantic-onnx-dynamic` instead. glibc 2.38 does not prove GCC 13's
//! libstdc++ is installed, and ort-sys features unified from elsewhere (`pkg-config`) are invisible here. Whatever this
//! file cannot tell is left to the linker.
//!
//! Pure logic: build.rs includes this file with `#[path]` and reads the environment; src/lib.rs compiles it for tests.

/// The oldest glibc the static archives of the locked ort-sys link against: the x86_64 and the aarch64
/// `libonnxruntime.a` (ONNX Runtime 1.31.0) both reference `__isoc23_strtol` and its siblings.
pub const STATIC_ORT_MIN_GLIBC: (u32, u32) = (2, 38);

/// The variables the check reads besides Cargo's own; build.rs prints `rerun-if-env-changed` for each.
pub const WATCHED_ENV: [&str; 6] = [
    "DOCS_RS",
    "ORT_LIB_PATH",
    "ORT_LIB_LOCATION",
    "CARGO_NET_OFFLINE",
    "ORT_SKIP_DOWNLOAD",
    "ORT_OFFLINE",
];

/// What the build script knows about this build.
#[derive(Debug)]
pub struct StaticOrtBuild {
    /// `semantic-onnx` is on.
    pub semantic_onnx: bool,
    /// `semantic-onnx-dynamic` is on: ort loads ONNX Runtime at run time and links nothing.
    pub semantic_onnx_dynamic: bool,
    /// `CARGO_CFG_TARGET_OS`.
    pub target_os: Option<String>,
    /// `CARGO_CFG_TARGET_ENV`.
    pub target_env: Option<String>,
    /// Cargo's `HOST` triple.
    pub host: Option<String>,
    /// Cargo's `TARGET` triple.
    pub target: Option<String>,
    /// `DOCS_RS` is set: ort-sys links nothing.
    pub docs_rs: bool,
    /// `ORT_LIB_PATH` or `ORT_LIB_LOCATION` is set (even empty): ort-sys links that runtime instead of the download.
    pub user_ort_lib: bool,
    /// The first of `CARGO_NET_OFFLINE`, `ORT_SKIP_DOWNLOAD` and `ORT_OFFLINE` that is set, in ort-sys's order.
    pub skip_download: Option<String>,
    /// `gnu_get_libc_version()` of the host the build script runs on, when that host has glibc.
    pub host_glibc: Option<String>,
}

/// Reads the build through `var` (build.rs passes `std::env::var(name).ok()`: set and valid UTF-8, the way ort-sys's
/// build/vars.rs reads these variables) and takes the host's glibc version from build.rs.
pub fn static_ort_build_from_env(
    var: impl Fn(&str) -> Option<String>,
    host_glibc: Option<String>,
) -> StaticOrtBuild {
    StaticOrtBuild {
        semantic_onnx: var("CARGO_FEATURE_SEMANTIC_ONNX").is_some(),
        semantic_onnx_dynamic: var("CARGO_FEATURE_SEMANTIC_ONNX_DYNAMIC").is_some(),
        target_os: var("CARGO_CFG_TARGET_OS"),
        target_env: var("CARGO_CFG_TARGET_ENV"),
        host: var("HOST"),
        target: var("TARGET"),
        docs_rs: var("DOCS_RS").is_some(),
        user_ort_lib: var("ORT_LIB_PATH").is_some() || var("ORT_LIB_LOCATION").is_some(),
        skip_download: ["CARGO_NET_OFFLINE", "ORT_SKIP_DOWNLOAD", "ORT_OFFLINE"]
            .into_iter()
            .find_map(&var),
        host_glibc,
    }
}

/// `major.minor` of a glibc version such as `2.35` or `2.38.9000`; `None` for anything else.
pub fn parse_glibc_version(version: &str) -> Option<(u32, u32)> {
    let number = |part: &str| -> Option<u32> {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    match version.split('.').collect::<Vec<_>>().as_slice() {
        [major, minor] => Some((number(major)?, number(minor)?)),
        [major, minor, patch] => {
            number(patch)?;
            Some((number(major)?, number(minor)?))
        }
        _ => None,
    }
}

/// ort-sys's `should_skip`: the download is off when the first skip variable that is set is `1` or `true`.
fn download_skipped(value: Option<&str>) -> bool {
    value.is_some_and(|value| value == "1" || value.to_lowercase() == "true")
}

/// The lines build.rs prints as `cargo::error=` when this build would link the static ONNX Runtime against a glibc
/// older than [`STATIC_ORT_MIN_GLIBC`]; `None` when it links something else or the facts are unknown.
pub fn static_ort_glibc_error(build: &StaticOrtBuild) -> Option<Vec<String>> {
    if !build.semantic_onnx || build.semantic_onnx_dynamic {
        return None;
    }
    if build.target_os.as_deref() != Some("linux") || build.target_env.as_deref() != Some("gnu") {
        return None;
    }
    if build.host.is_none() || build.host != build.target {
        return None;
    }
    if build.docs_rs || build.user_ort_lib || download_skipped(build.skip_download.as_deref()) {
        return None;
    }
    let found = build.host_glibc.as_deref()?;
    if parse_glibc_version(found)? >= STATIC_ORT_MIN_GLIBC {
        return None;
    }
    let (major, minor) = STATIC_ORT_MIN_GLIBC;
    Some(vec![
        format!(
            "goat2-host's default `semantic-onnx` feature links the prebuilt static ONNX Runtime that ort-sys \
             downloads; it needs glibc {major}.{minor} or newer and GCC 13's libstdc++, and this machine has glibc \
             {found}, so linking against this system's C library fails with undefined symbols such as \
             `__isoc23_strtol` (goat-si/goat#5544)."
        ),
        "Build goat2-host with the dynamically loaded ONNX Runtime, as the Linux release does: add \
         `--features goat2-host/semantic-onnx-dynamic` to every cargo command that builds it (build, check, clippy, \
         run, test), for example"
            .to_owned(),
        "    cargo test --locked -p goat2-host --features goat2-host/semantic-onnx-dynamic".to_owned(),
        "Packages that turn on goat2-memory's `semantic-onnx` some other way add `goat2-memory/semantic-onnx-dynamic` \
         to the features they already pass, for example `cargo run -p goat2-host-memory --example bekko_rss --features \
         semantic-onnx,goat2-memory/semantic-onnx-dynamic`."
            .to_owned(),
        "Semantic search in that build loads ONNX Runtime 1.31 at run time: libonnxruntime.so from ORT_DYLIB_PATH \
         (an absolute path), beside the executable, or from the system library path (README.md, Build & test)."
            .to_owned(),
    ])
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;

    const COMMAND: &str =
        "cargo test --locked -p goat2-host --features goat2-host/semantic-onnx-dynamic";

    /// Ubuntu 22.04 building goat2-host natively with its default features.
    fn jammy() -> StaticOrtBuild {
        StaticOrtBuild {
            semantic_onnx: true,
            semantic_onnx_dynamic: false,
            target_os: Some("linux".to_owned()),
            target_env: Some("gnu".to_owned()),
            host: Some("x86_64-unknown-linux-gnu".to_owned()),
            target: Some("x86_64-unknown-linux-gnu".to_owned()),
            docs_rs: false,
            user_ort_lib: false,
            skip_download: None,
            host_glibc: Some("2.35".to_owned()),
        }
    }

    fn with_glibc(version: &str) -> StaticOrtBuild {
        StaticOrtBuild {
            host_glibc: Some(version.to_owned()),
            ..jammy()
        }
    }

    fn some(value: &str) -> Option<String> {
        Some(value.to_owned())
    }

    #[test]
    fn parses_glibc_major_minor() {
        assert_eq!(parse_glibc_version("2.35"), Some((2, 35)));
        assert_eq!(parse_glibc_version("2.38"), Some((2, 38)));
        assert_eq!(parse_glibc_version("2.39"), Some((2, 39)));
        assert_eq!(parse_glibc_version("3.0"), Some((3, 0)));
        assert_eq!(parse_glibc_version("2.38.9000"), Some((2, 38)));
    }

    #[test]
    fn rejects_malformed_glibc_versions() {
        for version in [
            "",
            "2",
            "2.",
            ".35",
            "2.35.",
            "2.35.1.4",
            "2.x",
            "2.35-0ubuntu3",
            " 2.35",
            "2.35\n",
            "+2.35",
            "2.+35",
            "4294967296.1",
        ] {
            assert_eq!(parse_glibc_version(version), None, "{version:?}");
        }
    }

    #[test]
    fn refuses_native_static_ort_below_glibc_2_38() {
        for version in ["2.31", "2.35", "2.37", "2.37.9000"] {
            let lines = static_ort_glibc_error(&with_glibc(version))
                .unwrap_or_else(|| panic!("glibc {version} must be refused"));
            assert!(
                lines[0].contains(&format!("has glibc {version},")),
                "{lines:?}"
            );
        }
        let aarch64 = StaticOrtBuild {
            host: some("aarch64-unknown-linux-gnu"),
            target: some("aarch64-unknown-linux-gnu"),
            ..jammy()
        };
        assert!(static_ort_glibc_error(&aarch64).is_some());
    }

    #[test]
    fn the_error_names_the_working_commands() {
        let lines = static_ort_glibc_error(&jammy()).expect("Ubuntu 22.04 is refused");
        assert!(lines.iter().any(|line| line.trim() == COMMAND), "{lines:?}");
        let text = lines.join("\n");
        for wanted in [
            "--features semantic-onnx,goat2-memory/semantic-onnx-dynamic",
            "glibc 2.38 or newer",
            "has glibc 2.35,",
            "ORT_DYLIB_PATH",
        ] {
            assert!(text.contains(wanted), "{wanted:?} missing from {text}");
        }
        // One cargo::error= directive per entry: none blank, none with a line break.
        assert!(
            lines
                .iter()
                .all(|line| !line.trim().is_empty() && !line.contains(['\n', '\r'])),
            "{lines:?}"
        );
    }

    #[test]
    fn allows_glibc_2_38_and_newer() {
        for version in ["2.38", "2.38.9000", "2.39", "2.40", "3.0"] {
            assert_eq!(
                static_ort_glibc_error(&with_glibc(version)),
                None,
                "glibc {version}"
            );
        }
    }

    #[test]
    fn allows_builds_that_do_not_link_the_static_archive() {
        let cases = [
            (
                "semantic-onnx-dynamic",
                StaticOrtBuild {
                    semantic_onnx_dynamic: true,
                    ..jammy()
                },
            ),
            (
                "no semantic-onnx",
                StaticOrtBuild {
                    semantic_onnx: false,
                    ..jammy()
                },
            ),
            (
                "DOCS_RS",
                StaticOrtBuild {
                    docs_rs: true,
                    ..jammy()
                },
            ),
            (
                "user ONNX Runtime",
                StaticOrtBuild {
                    user_ort_lib: true,
                    ..jammy()
                },
            ),
            (
                "skip 1",
                StaticOrtBuild {
                    skip_download: some("1"),
                    ..jammy()
                },
            ),
            (
                "skip true",
                StaticOrtBuild {
                    skip_download: some("true"),
                    ..jammy()
                },
            ),
            (
                "skip TRUE",
                StaticOrtBuild {
                    skip_download: some("TRUE"),
                    ..jammy()
                },
            ),
        ];
        for (name, build) in cases {
            assert_eq!(static_ort_glibc_error(&build), None, "{name}");
        }
    }

    #[test]
    fn other_download_flag_values_still_download() {
        for value in ["0", "false", "yes", ""] {
            let build = StaticOrtBuild {
                skip_download: some(value),
                ..jammy()
            };
            assert!(static_ort_glibc_error(&build).is_some(), "{value:?}");
        }
    }

    #[test]
    fn allows_other_targets_and_cross_builds() {
        let cases = [
            (
                "macOS",
                StaticOrtBuild {
                    target_os: some("macos"),
                    target_env: some(""),
                    ..jammy()
                },
            ),
            (
                "Windows",
                StaticOrtBuild {
                    target_os: some("windows"),
                    target_env: some("msvc"),
                    ..jammy()
                },
            ),
            (
                "musl",
                StaticOrtBuild {
                    target_env: some("musl"),
                    ..jammy()
                },
            ),
            (
                "cross to aarch64",
                StaticOrtBuild {
                    target: some("aarch64-unknown-linux-gnu"),
                    ..jammy()
                },
            ),
            (
                "no HOST",
                StaticOrtBuild {
                    host: None,
                    ..jammy()
                },
            ),
            (
                "no TARGET",
                StaticOrtBuild {
                    target: None,
                    ..jammy()
                },
            ),
            (
                "neither",
                StaticOrtBuild {
                    host: None,
                    target: None,
                    ..jammy()
                },
            ),
        ];
        for (name, build) in cases {
            assert_eq!(static_ort_glibc_error(&build), None, "{name}");
        }
    }

    #[test]
    fn unknown_glibc_is_left_to_the_linker() {
        assert_eq!(
            static_ort_glibc_error(&StaticOrtBuild {
                host_glibc: None,
                ..jammy()
            }),
            None
        );
        assert_eq!(static_ort_glibc_error(&with_glibc("unknown")), None);
    }

    /// Cargo's variables for an Ubuntu 22.04 build of goat2-host with its default features.
    fn jammy_env() -> HashMap<&'static str, &'static str> {
        HashMap::from([
            ("CARGO_FEATURE_SEMANTIC_ONNX", "1"),
            ("CARGO_CFG_TARGET_OS", "linux"),
            ("CARGO_CFG_TARGET_ENV", "gnu"),
            ("HOST", "x86_64-unknown-linux-gnu"),
            ("TARGET", "x86_64-unknown-linux-gnu"),
        ])
    }

    fn with_env(extra: &[(&'static str, &'static str)]) -> HashMap<&'static str, &'static str> {
        let mut env = jammy_env();
        env.extend(extra.iter().copied());
        env
    }

    fn refused(env: &HashMap<&'static str, &'static str>) -> bool {
        let build = static_ort_build_from_env(
            |name| env.get(name).map(|value| (*value).to_owned()),
            some("2.35"),
        );
        static_ort_glibc_error(&build).is_some()
    }

    #[test]
    fn env_wiring_follows_ort_sys() {
        assert!(refused(&jammy_env()));
        // ort-sys links a runtime from a set ORT_LIB_PATH / ORT_LIB_LOCATION, even an empty one.
        assert!(!refused(&with_env(&[("ORT_LIB_PATH", "")])));
        assert!(!refused(&with_env(&[(
            "ORT_LIB_LOCATION",
            "/opt/onnxruntime/lib"
        )])));
        assert!(!refused(&with_env(&[("DOCS_RS", "")])));
        assert!(!refused(&with_env(&[(
            "CARGO_FEATURE_SEMANTIC_ONNX_DYNAMIC",
            "1"
        )])));
        // The first skip variable that is set decides: CARGO_NET_OFFLINE=0 downloads despite ORT_SKIP_DOWNLOAD=1.
        assert!(refused(&with_env(&[
            ("CARGO_NET_OFFLINE", "0"),
            ("ORT_SKIP_DOWNLOAD", "1")
        ])));
        assert!(!refused(&with_env(&[("ORT_SKIP_DOWNLOAD", "true")])));
        assert!(!refused(&with_env(&[("ORT_OFFLINE", "1")])));
        let mut without_feature = jammy_env();
        without_feature.remove("CARGO_FEATURE_SEMANTIC_ONNX");
        assert!(!refused(&without_feature));
    }

    /// build.rs prints rerun-if-env-changed for WATCHED_ENV only; Cargo reruns on its own variables by itself.
    #[test]
    fn every_non_cargo_variable_is_watched() {
        let asked = RefCell::new(Vec::new());
        static_ort_build_from_env(
            |name| {
                asked.borrow_mut().push(name.to_owned());
                None
            },
            None,
        );
        let asked = asked.into_inner();
        for name in &asked {
            let cargo_owned = name == "HOST"
                || name == "TARGET"
                || name.starts_with("CARGO_FEATURE_")
                || name.starts_with("CARGO_CFG_");
            assert!(
                cargo_owned || WATCHED_ENV.contains(&name.as_str()),
                "{name} is read but not watched"
            );
        }
        for name in WATCHED_ENV {
            assert!(
                asked.iter().any(|asked| asked == name),
                "{name} is watched but never read"
            );
        }
    }

    /// The remedies the error names exist and select ort's runtime loader.
    #[test]
    fn the_suggested_features_load_onnx_runtime_dynamically() {
        let has_line =
            |manifest: &str, wanted: &str| manifest.lines().any(|line| line.trim() == wanted);
        assert!(has_line(
            include_str!("../../goat2-host/Cargo.toml"),
            r#"semantic-onnx-dynamic = ["semantic-onnx", "goat2-memory/semantic-onnx-dynamic"]"#
        ));
        assert!(has_line(
            include_str!("../Cargo.toml"),
            r#"semantic-onnx-dynamic = ["semantic-onnx", "ort/load-dynamic"]"#
        ));
    }

    /// STATIC_ORT_MIN_GLIBC was measured on the archive ort-sys 2.0.0-rc.15 downloads (ONNX Runtime 1.31.0, whose
    /// `nm -u libonnxruntime.a` lists __isoc23_strtol and its siblings); another ort needs a new measurement.
    #[test]
    fn glibc_floor_was_measured_for_the_locked_ort() {
        let lock: Vec<&str> = include_str!("../../../Cargo.lock").lines().collect();
        for name in ["ort", "ort-sys"] {
            let entry = format!("name = \"{name}\"");
            let version = lock
                .iter()
                .position(|line| *line == entry)
                .and_then(|index| lock.get(index + 1))
                .copied();
            assert_eq!(
                version,
                Some("version = \"2.0.0-rc.15\""),
                "{name} moved: re-measure the static archive's glibc floor (nm -u libonnxruntime.a | grep -E \
                 '__isoc23_|_M_replace_cold'), then update STATIC_ORT_MIN_GLIBC and the error text"
            );
        }
    }
}
