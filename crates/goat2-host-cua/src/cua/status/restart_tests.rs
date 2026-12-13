use super::*;

// Node treats the driver's first argument ("mcp") as a script in the private state dir.
#[tokio::test]
async fn windows_restart_probe_recovers_one_eof_but_never_retries_version_mismatch() {
    for (fails, version, attempts, ready) in [
        (1, crate::cua::pin::DRIVER_VERSION, 2, true),
        (2, crate::cua::pin::DRIVER_VERSION, 2, false),
        (0, "wrong", 1, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let launch = DriverLaunch {
            executable: "node.exe".into(),
            state_dir: dir.path().to_owned(),
            helper: None,
        };
        let script = r#"
const fs = require("node:fs");
fs.appendFileSync("starts", "x");
require("node:readline").createInterface({ input: process.stdin }).on("line", line => {
  const { id, method, params } = JSON.parse(line);
  if (method === "initialize" && fs.statSync("starts").size <= FAILS) process.exit(1);
  if (id === undefined) return;
  const result = method === "initialize"
    ? { protocolVersion: params.protocolVersion, capabilities: { tools: {} },
        serverInfo: { name: "fake", version: "VERSION" } }
    : { content: [], structuredContent: { elevated: false, integrity_level: "Medium",
        integrity_level_rid: 8192, uia: true, post_message: true } };
  console.log(JSON.stringify({ jsonrpc: "2.0", id, result }));
});
"#
        .replace("FAILS", &fails.to_string())
        .replace("VERSION", version);
        std::fs::write(dir.path().join("mcp"), script).unwrap();
        let result = probe(&launch).await;
        assert_eq!(
            std::fs::read(dir.path().join("starts")).unwrap().len(),
            attempts
        );
        assert_eq!(matches!(result, Probe::Answered(_)), ready);
    }
}
