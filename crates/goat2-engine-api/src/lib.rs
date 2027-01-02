//! The engine seam shared by the host and every engine driver.
//!
//! `goat2-host` drives engines only through [EngineFactory] and [EngineSession]; drivers
//! (`goat2-engine-codex` in Part 1, Claude and ACP in Part 2) implement them. Trait and types
//! only, so drivers never depend on the host (`docs/structure/40_deps.md`). Owner: lane E.
//!
//! Driver results follow `docs/structure/30_wire.md`: a steer or turn start answers
//! `Accepted | Declined | RefusedUnowned | Unknown`, which the host records as `input.delivered`.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod agent_memory_limit;
pub mod aside_cli;
pub mod aside_skills;
pub mod audio;
pub mod brain_deadline;
pub mod cli;
pub mod cli_dirs;
#[cfg(windows)]
pub mod conpty;
pub mod external_volume;
pub mod fs_gate;
pub mod gemini_api;
pub mod goat_turn;
pub mod headless_auth;
pub mod home;
pub mod image_tokens;
pub mod install_lock;
pub mod loopback_callback;
pub mod macos_asks;
pub mod native_work;
pub mod node_inspector;
pub mod open_paths;
pub mod output_cap;
pub mod owned_groups;
#[cfg(windows)]
pub mod owner_acl;
pub mod path_env;
pub mod pending_command_registry;
pub mod pinned_spawn;
pub mod private_fs;
pub mod process;
pub mod retired_switch;
pub mod service_tier_policy;
pub mod spawn_guard;
pub mod tagged_section;
pub mod terminal_text;
pub mod time;
pub mod tool_assembler;
pub mod tool_media;
pub mod tool_redaction;
pub mod tool_schema_strict;
pub mod vault_fence;
pub mod verbatim;
pub mod version_cache;
pub mod windows_installs;
#[cfg(windows)]
pub mod windows_job;
pub mod windows_junction;
pub mod windows_path;
#[cfg(windows)]
pub mod windows_process;
pub mod windows_shim;

pub use goat2_contracts::{RESERVED_MCP_SERVER_NAME, is_reserved_mcp_server_name};
/// The folder beside an agent's sessions with one empty file for each session GOAT made for a single
/// answer. The storage cleanup removes those sessions without looking for a thread that names them.
pub const ONE_OFF_SESSIONS_DIR: &str = "goat-one-off";
pub use process::{DEFAULT_STDERR_TAIL_BYTES, GroupGuard, StderrTail, append_char_tail};
pub use time::{
    normalize_rfc3339, now_ms, now_rfc3339, parse_rfc3339_ms, rfc3339_after, rfc3339_ms,
};
pub use tool_redaction::{REDACTED_CREDENTIAL, REDACTED_HOME, ToolRedaction};

use async_trait::async_trait;
use std::collections::BTreeMap;
use std::path::PathBuf;

use goat2_contracts::{
    ChatAttachment, EngineConfig, EngineItemLocator, EngineRef, EngineTurnRef, InputId, ItemId,
    ProviderAuthMethod, ProviderAuthState, ProviderCapabilities, ProviderInstallState,
    ProviderInstanceId, ProviderProbeResult, ProviderSetup, ProviderUsageSnapshot, RequestKind,
    RunId, ThreadId, TurnItem, TurnItemStatus,
};
use tokio::sync::mpsc;

#[path = "lib/session_spec.rs"]
mod session_spec;
pub use session_spec::*;
#[path = "lib/account_signal.rs"]
mod account_signal;
pub use account_signal::*;
#[path = "lib/events.rs"]
mod events;
pub use events::*;
#[path = "lib/call_guard.rs"]
mod call_guard;
pub use call_guard::*;
#[path = "lib/schema_failure.rs"]
mod schema_failure;
pub use schema_failure::*;
#[path = "lib/empty_thinking.rs"]
mod empty_thinking;
pub use empty_thinking::*;
#[path = "lib/echo_loop.rs"]
mod echo_loop;
pub use echo_loop::*;
#[path = "lib/policy_refusal.rs"]
mod policy_refusal;
pub use policy_refusal::*;
#[path = "lib/refusal_recovery.rs"]
mod refusal_recovery;
pub use refusal_recovery::*;
#[path = "lib/thinking_beta.rs"]
mod thinking_beta;
pub use thinking_beta::*;
#[path = "lib/factory.rs"]
mod factory;
pub use factory::*;
#[path = "lib/session.rs"]
mod session;
pub use session::*;
#[path = "lib/session_removal.rs"]
mod session_removal;
pub use session_removal::*;

#[cfg(test)]
mod launch_spec_tests {
    use super::{ExternalMcpTransport, LaunchSpec, ProviderTarget, ResolvedExternalMcpServer};

    #[test]
    fn debug_never_prints_environment_values() {
        let spec = LaunchSpec {
            binary: Some("/usr/local/bin/codex".into()),
            args: vec!["--profile".into(), "work".into()],
            env: [("OPENAI_API_KEY".to_owned(), "sk-SECRET-VALUE".to_owned())].into(),
        };
        let target = ProviderTarget {
            instance_id: "codex".into(),
            launch: Some(spec.clone()),
            home: Some("/data/provider-homes/codex-2".into()),
            shared_home: Some("/Users/someone/.codex-work".into()),
            server_url: None,
            server_password: None,
        };
        for printed in [
            format!("{spec:?}"),
            format!("{target:?}"),
            format!("{target:#?}"),
        ] {
            assert!(!printed.contains("sk-SECRET-VALUE"), "{printed}");
            assert!(printed.contains("OPENAI_API_KEY"), "{printed}");
            assert!(printed.contains("/usr/local/bin/codex"), "{printed}");
        }
        for printed in [format!("{target:?}"), format!("{target:#?}")] {
            assert!(!printed.contains("provider-homes"), "{printed}");
            assert!(!printed.contains(".codex-work"), "{printed}");
        }
    }

    #[test]
    fn debug_redacts_server_password() {
        let with_pw = ProviderTarget {
            instance_id: "opencode".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: Some("http://127.0.0.1:4096".into()),
            server_password: Some("super-secret-opencode-pw-99".into()),
        };
        for printed in [format!("{with_pw:?}"), format!("{with_pw:#?}")] {
            assert!(
                !printed.contains("super-secret-opencode-pw-99"),
                "server_password leaked in Debug: {printed}"
            );
            assert!(printed.contains("http://127.0.0.1:4096"), "{printed}");
            assert!(printed.contains("<redacted>"), "{printed}");
        }

        let without_pw = ProviderTarget {
            server_password: None,
            ..with_pw
        };
        let printed = format!("{without_pw:?}");
        assert!(printed.contains("server_password: \"<none>\""), "{printed}");
    }

    #[test]
    fn external_mcp_debug_redacts_secrets_and_secret_values_skips_empty() {
        let stdio = ResolvedExternalMcpServer {
            name: "filesystem".into(),
            provider_name: "filesystem_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-fs".into()],
                env: [
                    ("API_KEY".to_owned(), "sk-stdio-canary-12345".to_owned()),
                    ("EMPTY_VAR".to_owned(), String::new()),
                ]
                .into(),
            },
        };
        let http = ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: [
                    (
                        "Authorization".to_owned(),
                        "Bearer http-canary-67890".to_owned(),
                    ),
                    ("X-Empty".to_owned(), String::new()),
                ]
                .into(),
            },
        };

        for printed in [format!("{stdio:?}"), format!("{stdio:#?}")] {
            assert!(!printed.contains("sk-stdio-canary-12345"), "{printed}");
            assert!(printed.contains("filesystem_goat"), "{printed}");
            assert!(printed.contains("API_KEY"), "{printed}");
            assert!(printed.contains("EMPTY_VAR"), "{printed}");
            assert!(printed.contains("<redacted>"), "{printed}");
        }
        let transport_printed = format!("{:?}", stdio.transport);
        assert!(
            !transport_printed.contains("sk-stdio-canary-12345"),
            "{transport_printed}"
        );
        assert!(transport_printed.contains("API_KEY"), "{transport_printed}");
        assert!(
            transport_printed.contains("<redacted>"),
            "{transport_printed}"
        );

        for printed in [format!("{http:?}"), format!("{http:#?}")] {
            assert!(!printed.contains("http-canary-67890"), "{printed}");
            assert!(printed.contains("linear_goat"), "{printed}");
            assert!(printed.contains("Authorization"), "{printed}");
            assert!(printed.contains("X-Empty"), "{printed}");
            assert!(printed.contains("<redacted>"), "{printed}");
        }
        let http_transport_printed = format!("{:?}", http.transport);
        assert!(
            !http_transport_printed.contains("http-canary-67890"),
            "{http_transport_printed}"
        );
        assert!(
            http_transport_printed.contains("Authorization"),
            "{http_transport_printed}"
        );
        assert!(
            http_transport_printed.contains("<redacted>"),
            "{http_transport_printed}"
        );

        let stdio_secrets: Vec<&str> = stdio.secret_values().collect();
        assert_eq!(stdio_secrets, vec!["sk-stdio-canary-12345"]);

        let http_secrets: Vec<&str> = http.secret_values().collect();
        assert_eq!(http_secrets, vec!["Bearer http-canary-67890"]);
    }

    #[test]
    fn redactable_secret_values_filters_benign_and_short_env_vars() {
        let stdio = ResolvedExternalMcpServer {
            name: "filesystem".into(),
            provider_name: "filesystem_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec![],
                env: [
                    ("DEBUG".to_owned(), "1".to_owned()),
                    ("NODE_ENV".to_owned(), "production".to_owned()),
                    ("AUTHOR".to_owned(), "Christopher Nolan".to_owned()),
                    ("API_KEY".to_owned(), "short".to_owned()),
                    ("GITHUB_TOKEN".to_owned(), "   1234567   ".to_owned()),
                    (
                        "OPENAI_API_KEY".to_owned(),
                        "sk-stdio-canary-12345".to_owned(),
                    ),
                    ("AUTH".to_owned(), "auth-secret-99999".to_owned()),
                    ("DB_PASSWORD".to_owned(), "pw-secret-abcdef".to_owned()),
                ]
                .into(),
            },
        };
        let http = ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: [
                    ("X-Flag".to_owned(), "1".to_owned()),
                    (
                        "X-Custom-Header".to_owned(),
                        "custom-header-secret".to_owned(),
                    ),
                    (
                        "Authorization".to_owned(),
                        "Bearer http-canary-67890".to_owned(),
                    ),
                ]
                .into(),
            },
        };

        let stdio_redacted: Vec<&str> = stdio.redactable_secret_values().collect();
        assert_eq!(
            stdio_redacted,
            vec![
                "auth-secret-99999",
                "pw-secret-abcdef",
                "sk-stdio-canary-12345",
            ]
        );
        let http_redacted: Vec<&str> = http.redactable_secret_values().collect();
        assert_eq!(
            http_redacted,
            vec!["Bearer http-canary-67890", "custom-header-secret"]
        );
    }

    #[test]
    fn session_skills_safe_env_enforces_allowlist_and_redacts_debug() {
        let mut skills = super::SessionSkills {
            code_mode_skill_path: Some(std::path::PathBuf::from(
                "/data/builtin-skills/code-mode/SKILL.md",
            )),
            ..Default::default()
        };
        assert!(skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on"));
        assert!(skills.set_safe_env("GOAT_BROWSER_TOOLS", "off"));
        assert!(skills.set_safe_env("GOAT_CUA_SKILL_PATH", "/tmp/computer-use/SKILL.md"));
        assert!(skills.set_safe_env("GOAT_CODE_MODE_SKILL", "on"));
        assert!(skills.set_safe_env("GOAT_CODE_MODE_SKILL_PATH", "/tmp/code-mode/SKILL.md"));
        // Rejects non-allowlisted / secret keys and NUL bytes.
        assert!(!skills.set_safe_env("GOAT_CUA_LEASE_AUTHORIZATION", "Bearer secret"));
        assert!(!skills.set_safe_env("OPENAI_API_KEY", "sk-secret-123"));
        assert!(!skills.set_safe_env("GOAT_MCP_BEARER_TOKEN", "tok-secret"));
        assert!(!skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on\0bad"));
        assert!(!skills.set_safe_env("GOAT_CODE_MODE_SKILL", "on\0bad"));

        // Even if inserted directly into runtime_env, safe_env filters them out.
        skills
            .runtime_env
            .insert("AWS_SECRET_ACCESS_KEY".to_owned(), "aws-secret".to_owned());
        skills
            .runtime_env
            .insert("GOAT_CUA_LEASE_AUTHORIZATION".to_owned(), "leak".to_owned());

        let safe = skills.safe_env();
        assert_eq!(
            safe,
            vec![
                ("GOAT_BROWSER_TOOLS".to_owned(), "off".to_owned()),
                ("GOAT_CODE_MODE_SKILL".to_owned(), "on".to_owned()),
                (
                    "GOAT_CODE_MODE_SKILL_PATH".to_owned(),
                    "/tmp/code-mode/SKILL.md".to_owned()
                ),
                (
                    "GOAT_CUA_SKILL_PATH".to_owned(),
                    "/tmp/computer-use/SKILL.md".to_owned()
                ),
                ("GOAT_SCREEN_CODE_SKILL".to_owned(), "on".to_owned()),
            ]
        );

        let dbg = format!("{skills:?}");
        assert!(dbg.contains("GOAT_SCREEN_CODE_SKILL"));
        assert!(dbg.contains("GOAT_CODE_MODE_SKILL"));
        assert!(dbg.contains("code_mode_skill_path"));
        assert!(dbg.contains("/data/builtin-skills/code-mode/SKILL.md"));
        assert!(dbg.contains("<redacted>"));
        assert!(!dbg.contains("aws-secret"));
        assert!(!dbg.contains("/tmp/computer-use/SKILL.md"));
        assert!(!dbg.contains("/tmp/code-mode/SKILL.md"));
    }
}
