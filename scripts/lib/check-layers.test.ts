import test from "node:test";
import assert from "node:assert/strict";
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { layersPython } from "./layers-python.ts";

const CHECKER = fileURLToPath(new URL("../check-layers.py", import.meta.url));
const REPO_ROOT = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");

const tempDirs: string[] = [];
test.after(() => {
  for (const dir of tempDirs) NodeFS.rmSync(dir, { recursive: true, force: true });
});

function makeWorkspace(manifests: Record<string, string>): string {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-check-layers-"));
  tempDirs.push(root);
  for (const [rel, content] of Object.entries(manifests)) {
    const full = NodePath.join(root, rel);
    NodeFS.mkdirSync(NodePath.dirname(full), { recursive: true });
    NodeFS.writeFileSync(full, content);
    if (rel !== "Cargo.toml" && rel.endsWith("/Cargo.toml")) {
      const libRs = NodePath.join(NodePath.dirname(full), "src", "lib.rs");
      NodeFS.mkdirSync(NodePath.dirname(libRs), { recursive: true });
      NodeFS.writeFileSync(libRs, "");
    }
  }
  return root;
}

function runCheck(args: readonly string[], input?: string): { status: number | null; stdout: string; stderr: string } {
  const res = NodeChildProcess.spawnSync(layersPython(), [CHECKER, ...args], {
    input,
    encoding: "utf8",
  });
  return { status: res.status, stdout: res.stdout, stderr: res.stderr };
}

test("valid layered Rust workspace manifests pass --manifests --json", () => {
  const root = makeWorkspace({
    "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n[workspace.dependencies]\nbase = { path = "crates/base" }\n',
    "crates/base/Cargo.toml": '[package]\nname = "base"\nversion = "0.1.0"\n[package.metadata.goat2]\nlayer = 0\n',
    "crates/mid/Cargo.toml":
      '[package]\nname = "mid"\nversion = "0.1.0"\n[package.metadata.goat2]\nlayer = 1\nsame_layer_deps = ["peer"]\n[dependencies]\nbase = { workspace = true }\npeer = { path = "../peer" }\n',
    "crates/peer/Cargo.toml": '[package]\nname = "peer"\nversion = "0.1.0"\n[package.metadata.goat2]\nlayer = 1\n',
  });
  const res = runCheck(["--manifests", "--root", root, "--json"]);
  assert.equal(res.status, 0, res.stderr || res.stdout);
  const report = JSON.parse(res.stdout) as { crates: number; missing: unknown[]; violations: unknown[] };
  assert.equal(report.crates, 3);
  assert.deepEqual(report.missing, []);
  assert.deepEqual(report.violations, []);
});

test("fails on missing layer, upward layer dependency, unlisted same-layer dep, and invalid same_layer_deps", () => {
  const root = makeWorkspace({
    "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n',
    "crates/unlayered/Cargo.toml": '[package]\nname = "unlayered"\nversion = "0.1.0"\n',
    "crates/low/Cargo.toml":
      '[package]\nname = "low"\nversion = "0.1.0"\n[package.metadata.goat2]\nlayer = 0\n[dependencies]\nhigh = { path = "../high" }\n',
    "crates/high/Cargo.toml":
      '[package]\nname = "high"\nversion = "0.1.0"\n[package.metadata.goat2]\nlayer = 1\nsame_layer_deps = ["low"]\n[dev-dependencies]\nsibling = { path = "../sibling" }\n',
    "crates/sibling/Cargo.toml": '[package]\nname = "sibling"\nversion = "0.1.0"\n[package.metadata.goat2]\nlayer = 1\n',
  });
  const res = runCheck(["--manifests", "--root", root, "--json"]);
  assert.equal(res.status, 1, res.stdout);
  const report = JSON.parse(res.stdout) as {
    missing: Array<{ crate: string }>;
    violations: Array<{ crate: string; dep: string; kind: string }>;
  };
  assert.deepEqual(report.missing.map((m) => m.crate), ["unlayered"]);
  assert.deepEqual(
    report.violations.map((v) => `${v.crate}->${v.dep}(${v.kind})`),
    ["high->sibling(dev)", "high->low(same_layer_deps)", "low->high(normal)"],
  );
});

test("validates cargo metadata JSON via stdin and rejects invalid JSON", () => {
  const meta = JSON.stringify({
    workspace_root: "/ws",
    workspace_members: ["a 0.1.0", "b 0.1.0"],
    packages: [
      { id: "a 0.1.0", name: "a", manifest_path: "/ws/a/Cargo.toml", metadata: { goat2: { layer: 0 } }, dependencies: [{ name: "b", kind: null }] },
      { id: "b 0.1.0", name: "b", manifest_path: "/ws/b/Cargo.toml", metadata: { goat2: { layer: 1 } }, dependencies: [] },
    ],
  });
  const bad = runCheck(["--json"], meta);
  assert.equal(bad.status, 1);
  assert.equal((JSON.parse(bad.stdout) as { violations: unknown[] }).violations.length, 1);

  const malformed = runCheck([], "{not-json");
  assert.equal(malformed.status, 2);
});

test("live repository Rust workspace passes scripts/check-layers.py --manifests --json", () => {
  const res = runCheck(["--manifests", "--root", REPO_ROOT, "--json"]);
  assert.equal(res.status, 0, res.stderr || res.stdout);
  const report = JSON.parse(res.stdout) as { crates: number; missing: unknown[]; violations: unknown[] };
  assert.ok(report.crates > 0);
  assert.deepEqual(report.missing, []);
  assert.deepEqual(report.violations, []);
});
