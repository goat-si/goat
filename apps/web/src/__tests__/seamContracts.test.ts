import { existsSync, readFileSync, readdirSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { readMemoryStatusDetail } from "../host/memory";
import { memory_status_snapshot__example } from "../../../../packages/contracts-rs/test/fixtures.gen";
import type { MemoryStatusSnapshot } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

const root = resolve(import.meta.dirname, "../../../..");
const source = (path: string) => readFileSync(resolve(root, path), "utf8");
// A Rust module file plus every non-test file of its module directory (`ws/mod.rs` -> `ws/**`, `core/commands.rs` ->
// `core/commands/**`), so splitting a module into topic files (#4365 for goat2-host-ws) keeps its handlers in view.
const isRustTest = (name: string) => name === "tests.rs" || name.endsWith("_tests.rs") || name === "tests";
const rustTree = (dir: string): string[] =>
  readdirSync(dir, { withFileTypes: true })
    .filter((entry) => !isRustTest(entry.name))
    .sort((a, b) => a.name.localeCompare(b.name))
    .flatMap((entry) => (entry.isDirectory() ? rustTree(join(dir, entry.name)) : entry.name.endsWith(".rs") ? [join(dir, entry.name)] : []));
const rustModuleSource = (path: string) => {
  const file = resolve(root, path);
  const dir = basename(file) === "mod.rs" ? dirname(file) : file.replace(/\.rs$/, "");
  const files = [file, ...(existsSync(dir) ? rustTree(dir).filter((f) => f !== file) : [])];
  return files.map((f) => readFileSync(f, "utf8")).join("\n");
};
// A Rust file plus every non-test file it loads with `#[path = "..."] mod x;`, and the files those load in turn
// (`ws/phone.rs` -> `phone_policy.rs` -> `phone_policy_bot_channel.rs`), so a topic split keeps the phone policy in view.
const rustPathModuleSource = (path: string) => {
  const seen = new Set<string>();
  const read = (file: string): string[] => {
    if (seen.has(file)) return [];
    seen.add(file);
    const text = readFileSync(file, "utf8");
    const linked = [...text.matchAll(/#\[path\s*=\s*"([^"]+)"\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+;/g)].map((m) => resolve(dirname(file), m[1]!));
    return [text, ...linked.filter((f) => !isRustTest(basename(f))).flatMap((f) => read(f))];
  };
  return read(resolve(root, path)).join("\n");
};

describe("cross-language seam contracts", () => {
  it("uses the local environment only as a fallback, without confusing a node id", () => {
    expect(GOAT2_ENVIRONMENT_ID).toBe("goat2-local");
    const bridge = source("packages/usage-model/src/v1Bridge.ts");
    expect(bridge).toMatch(/hostId\?\.trim\(\)\s*\|\|\s*"goat2-local"/);
    expect("node-123".trim() || GOAT2_ENVIRONMENT_ID).toBe("node-123");
    expect("  ".trim() || GOAT2_ENVIRONMENT_ID).toBe(GOAT2_ENVIRONMENT_ID);
  });

  it("accounts for every declared server capability and enabled handlers", () => {
    const config = source("apps/web/src/state/server.ts");
    const declaration = config.split("export interface Goat2ServerConfig")[1]?.split("readonly capabilities: {")[1]?.split("\n    };")[0];
    expect(declaration).toBeDefined();
    const declared = [...declaration!.matchAll(/^\s{6}readonly (\w+)\??:/gm)].map(m => m[1]!);
    const expected = ["storageUsage", "storageScan", "modelCatalogRefresh", "projectProviderInstanceOverrides", "providerInstancePreconditions", "projectSettingsOverrides", "pullRequests", "threadPullRequests", "projectCloneTracking", "memory", "worktreeRestore"];
    expect(declared.sort()).toEqual(expected.sort());
    const configBlock = config.split("const configValueAtom =")[1]?.split("capabilities: {")[1]?.split("\n        },")[0];
    expect(configBlock).toBeDefined();
    const flags = Object.fromEntries([...configBlock!.matchAll(/^\s{10}(\w+):\s*([^,\n]+),/gm)].map(m => [m[1]!, m[2]!.trim()]));
    expect(flags).toEqual({
      projectCloneTracking: "true",
      storageUsage: "true",
      storageScan: "false",
      modelCatalogRefresh: "true",
      projectProviderInstanceOverrides: "false",
      providerInstancePreconditions: "false",
      worktreeRestore: "get(cleanupReadyAtom)",
    });
    const handlers: Record<string, [string, RegExp]> = {
      projectCloneTracking: ["crates/goat2-host-ws/src/ws/mod.rs", /ClientFrame::SubscribeProjectClones\s*\{[^}]*\}\s*=>/],
      storageUsage: ["crates/goat2-host-ws/src/ws/mod.rs", /ClientFrame::SubscribeHostStatus/],
      modelCatalogRefresh: ["crates/goat2-host-ws/src/ws/mod.rs", /ClientFrame::RefreshProviders/],
      worktreeRestore: ["crates/goat2-host-core/src/core/commands.rs", /Command::RestoreThreadWorkspace\s*\{/],
      commandOutputStreaming: ["crates/goat2-host-ws/src/ws/streams.rs", /ContentStreamKind::CommandOutput/],
    };
    for (const [flag, state] of Object.entries(flags)) {
      if (state === "false") continue;
      expect(handlers[flag], `missing handler mapping: ${flag}`).toBeDefined();
      const [file, handler] = handlers[flag]!;
      expect(rustModuleSource(file), flag).toMatch(handler);
    }
    const entities = source("apps/web/src/state/entities.ts");
    expect(entities).toMatch(/capabilities:\s*\{\s*commandOutputStreaming:\s*true\s*\}/);
    expect(rustModuleSource(handlers.commandOutputStreaming![0])).toMatch(handlers.commandOutputStreaming![1]);
    const fallback = source("apps/web/src/components/settings/SettingsScopeContext.tsx");
    expect(fallback).toMatch(/storageUsage:\s*true/);
    expect(fallback).toMatch(/modelCatalogRefresh:\s*true/);
    expect(fallback).toMatch(/storageScan:\s*false/);
    expect(handlers["inventedCapability"]).toBeUndefined();
  });

  it("keeps shared runtime desktop-only frames outside the phone allowlist", () => {
    const phone = rustPathModuleSource("crates/goat2-host-ws/src/ws/phone.rs");
    const policy = phone.split("// LocalUiOnly: explicit product & security boundaries")[1]?.split("=> PhoneFramePolicy::LocalUiOnly,")[0];
    expect(policy).toBeDefined();
    const variants = new Set([...policy!.matchAll(/ClientFrame::([A-Za-z0-9_]+)/g)].map(m => m[1]!.replace(/([a-z0-9])([A-Z])/g, "$1_$2").toLowerCase()));
    const fullPolicy = phone.split("pub fn phone_frame_policy")[1]?.split("pub fn phone_frame_allowed_for_scopes")[0];
    expect(fullPolicy).toBeDefined();
    const classified = new Set([...fullPolicy!.matchAll(/ClientFrame::([A-Za-z0-9_]+)/g)].map(m => m[1]!.replace(/([a-z0-9])([A-Z])/g, "$1_$2").toLowerCase()));
    const dir = resolve(root, "packages/client-runtime/src/goat2");
    const files = readdirSync(dir).filter(f => f.endsWith(".ts") && !f.endsWith(".test.ts"));
    const frames = files.flatMap(f => [...source(`packages/client-runtime/src/goat2/${f}`).matchAll(/\.(?:subscribe|read|command)\(\s*\{\s*type:\s*"([a-z_]+)"/g)].map(m => `${f}:${m[1]}`));
    expect(frames.length).toBeGreaterThan(10);
    expect(frames.filter(frame => !classified.has(frame.split(":")[1]!))).toEqual([]);
    // The runtime is shared by desktop and phone. These are the only frames it may construct
    // while the paired-phone policy intentionally denies them; any new mismatch is a seam bug.
    // git_create_branch / git_checkout_branch are phone frames under source-control:write since
    // goat2_rp_phone_branch_ops (train 31b); branch delete stays desktop-only.
    // Webhook routine history (request payloads) and URL token rotation stay with the local owner UI.
    const desktopOnly = new Set([
      "git_delete_branch",
      "list_webhook_deliveries",
      "native_app_icon_url",
      "resume_computer_use",
      "rotate_webhook_token",
    ]);
    const denied = new Set(frames.filter(frame => variants.has(frame.split(":")[1]!)).map(frame => frame.split(":")[1]!));
    expect(denied).toEqual(desktopOnly);
    // slack_channel is classified per op (slack_channel_policy): the token-free ops reach a paired phone, while
    // configure, search token writes, and disconnect stay on the desktop.
    expect(classified.has("slack_channel")).toBe(true);
    expect(variants.has("slack_channel")).toBe(false);
    const slackPolicy = phone.split("pub fn slack_channel_policy")[1]?.split("\n}\n")[0];
    expect(slackPolicy?.replace(/\s+/g, " ")).toContain(
      "Op::Configure { .. } | Op::SetSearchToken { .. } | Op::Disconnect { .. } => { PhoneFramePolicy::LocalUiOnly }",
    );
    expect(classified.has("git_init")).toBe(true);
    expect(variants.has("git_init")).toBe(false);
    expect(variants.has("subscribe_memory")).toBe(false);
    expect(variants.has("update_scheduled_task")).toBe(false); // conditionally allowed
    // Every webhook routine frame is LocalUiOnly on a phone, including test and replay, which the
    // runtime builds outside the `.command({ type })` shape the scan above reads.
    for (const frame of ["list_webhook_deliveries", "test_webhook_task", "replay_webhook_delivery", "rotate_webhook_token"]) {
      expect(variants.has(frame), frame).toBe(true);
    }
    expect(variants.has("subscribe_storage_cleanup")).toBe(true);
    expect(variants.has("not_a_frame")).toBe(false);
  });

  it("uses Rust's false defaults for omitted memory booleans", () => {
    const currentHost = { ...memory_status_snapshot__example, memoryRootPath: "/memory" } as MemoryStatusSnapshot;
    const omitted = readMemoryStatusDetail(currentHost);
    expect(omitted.dreamEnabled).toBe(false);
    expect(omitted.dreamRequireL1Approval).toBe(false);
    expect(omitted.hasGitDir).toBe(false);
    const explicit = readMemoryStatusDetail({ ...currentHost, dreamEnabled: true, dreamRequireL1Approval: true, hasGitDir: true } as MemoryStatusSnapshot);
    expect(explicit.dreamEnabled).toBe(true);
    expect(explicit.dreamRequireL1Approval).toBe(true);
    expect(explicit.hasGitDir).toBe(true);
  });

});
