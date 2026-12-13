// Runs the document viewer isolation probe against a real Electron (manual proof for the desktop half of the
// zero-exfiltration viewer; node:test covers the same module with fakes in src/security/docViewerIsolation.test.ts).
// Builds doc-viewer-isolation-probe.main.ts into a scratch folder, starts Electron with a scrubbed environment and its
// own user data there, and prints the probe's JSON result.
//
// node apps/desktop/scripts/doc-viewer-isolation-probe.ts
import { spawnSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "rolldown";

const here = dirname(fileURLToPath(import.meta.url));
const scratch = join(homedir(), ".cache", "goat2", "scratch", "doc-viewer", "probe");
rmSync(scratch, { recursive: true, force: true });
mkdirSync(scratch, { recursive: true });

await build({
  input: join(here, "doc-viewer-isolation-probe.main.ts"),
  platform: "node",
  external: [/^electron$/u, /^node:/u],
  logLevel: "warn",
  output: { file: join(scratch, "main.mjs"), format: "esm", codeSplitting: false },
});
writeFileSync(join(scratch, "package.json"), JSON.stringify({ name: "doc-viewer-probe", main: "main.mjs", type: "module" }));

const electron = createRequire(join(here, "..", "package.json"))("electron") as string;
const env: NodeJS.ProcessEnv = {};
for (const [key, value] of Object.entries(process.env)) {
  if (/^(GOAT2_|GOAT_|T3CODE_|T3_ACP_MCP_)/u.test(key) || key === "ELECTRON_RUN_AS_NODE") continue;
  env[key] = value;
}
env.DOC_VIEWER_PROBE_DIR = scratch;
const run = spawnSync(electron, [scratch], { env, encoding: "utf8", timeout: 180_000, windowsHide: true });
const line = (run.stdout ?? "").split("\n").find((entry) => entry.startsWith("DOC_VIEWER_PROBE_"));
console.log(line ?? "no probe output\n" + (run.stdout ?? "") + (run.stderr ?? ""));
rmSync(scratch, { recursive: true, force: true });
process.exit(line?.startsWith("DOC_VIEWER_PROBE_RESULT ") ? 0 : 1);
