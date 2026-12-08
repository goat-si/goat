//! The GOAT 2 host's UI bearer token (GOAT2_HOST_TOKEN) must never reach an engine child:
//! not the engine helper, not a Pi/OmO session, not the Pi version probe. Own test binary because it
//! sets process environment variables.

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

#[cfg(unix)]
use goat2_engine_api::EngineFactory;
use goat2_engine_sdk::process::{ChildProcess, Launch};
#[cfg(unix)]
use goat2_engine_sdk::{PiFactory, PiProfile};
use tokio::io::AsyncBufReadExt;

fn set_host_env() {
    // SAFETY: this test binary only; set before any child is spawned, same values in every test.
    unsafe {
        std::env::set_var("GOAT2_HOST_TOKEN", "ui-secret");
        std::env::set_var("GOAT2_PASSKEY_BRIDGE_TOKEN", "passkey-secret");
        std::env::set_var("GOAT2_PASSKEY_BRIDGE_SOCKET", "/tmp/passkey.sock");
        std::env::set_var("GOAT2_PASSKEY_HELPER", "/tmp/passkey-helper");
        std::env::set_var("GOAT2_DATA_DIR", "/tmp/live-goat2-data");
        std::env::set_var("GOAT2_FORGE_HELPER_ENTRY", "/app/forge-helper.js");
        std::env::set_var("ELECTRON_RUN_AS_NODE", "1");
        std::env::set_var("GOAT2_SDK_IDENTITY_TEST_SETTING", "kept");
    }
}

#[tokio::test]
async fn launched_children_do_not_inherit_the_host_ui_token() {
    set_host_env();
    let launch = Launch::new("/bin/sh")
        .arg("-c")
        .arg("echo \"[$GOAT2_HOST_TOKEN][$GOAT2_PASSKEY_BRIDGE_TOKEN][$GOAT2_PASSKEY_BRIDGE_SOCKET][$GOAT2_PASSKEY_HELPER][$GOAT2_DATA_DIR][$GOAT2_FORGE_HELPER_ENTRY][$ELECTRON_RUN_AS_NODE][$GOAT2_SDK_IDENTITY_TEST_SETTING]\"")
        .without_host_identity();
    let mut child = ChildProcess::spawn(&launch).unwrap();
    let stdout = child.take_stdout().unwrap();
    let mut line = String::new();
    tokio::io::BufReader::new(stdout)
        .read_line(&mut line)
        .await
        .unwrap();
    assert_eq!(line.trim_end(), "[][][][][][][][kept]");
    child.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn the_pi_version_probe_does_not_inherit_the_host_ui_token() {
    set_host_env();
    let dir = std::env::temp_dir().join(format!("goat2-sdk-identity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("env.txt");
    let script = dir.join("pi");
    test_script::write_script(
        &script,
        &format!(
            "#!/bin/sh\nprintf '[%s][%s][%s][%s][%s][%s][%s][%s]' \"$GOAT2_HOST_TOKEN\" \"$GOAT2_PASSKEY_BRIDGE_TOKEN\" \"$GOAT2_PASSKEY_BRIDGE_SOCKET\" \"$GOAT2_PASSKEY_HELPER\" \"$GOAT2_DATA_DIR\" \"$GOAT2_FORGE_HELPER_ENTRY\" \"$ELECTRON_RUN_AS_NODE\" \"$GOAT2_SDK_IDENTITY_TEST_SETTING\" > '{}'\nexit 3\n",
            out.display()
        ),
    );
    let factory = PiFactory::new(PiProfile::Pi).with_binary(&script);
    // The fake fails its version command on purpose; only the environment it saw matters.
    let _ = factory.probe().await;
    let seen = std::fs::read_to_string(&out).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(seen, "[][][][][][][][kept]");
}
