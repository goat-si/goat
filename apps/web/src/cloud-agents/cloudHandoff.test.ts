import { describe, expect, it, vi } from "vitest";
import type { GitActionResult, GitStatusResult, WorkspaceEntry } from "@goat2/contracts-rs";
import { FakeCloudAgents, withLocalWork } from "../host/fakeCloudAgents.ts";
import { branchIsOnRemote, handoffBlock, handoffBranch, HandoffRemoteError, HANDOFF_MAX_FILES, looksSecret, pushHandoff, readHandoffPreview, safeSelection, type HandoffPort } from "./cloudHandoff.ts";

const statusOf = (scene: FakeCloudAgents): GitStatusResult => {
  const answer = scene.answer({ type: "git_status", reqId: "r", clientRequestId: "c", cwd: "/repo" });
  if (!answer?.value?.gitStatus) throw new Error("no status");
  return answer.value.gitStatus;
};
const listOf = (scene: FakeCloudAgents) => async (folder: string): Promise<ReadonlyArray<WorkspaceEntry>> => {
  const entries = scene.folders[folder];
  if (!entries) throw new Error("no folder " + folder);
  return entries;
};

describe("what leaves this machine", () => {
  it("lists a new folder file by file, so a secret inside it is seen", async () => {
    const scene = withLocalWork(new FakeCloudAgents());
    const preview = await readHandoffPreview(statusOf(scene), listOf(scene));
    expect(preview.files.map((file) => [file.path, file.secret])).toEqual([
      [".env.local", true], ["services/api/.env", true],
      ["apps/web/src/search/index.ts", false], ["apps/web/src/search/rank.ts", false], ["services/api/routes/health.ts", false], ["services/api/server.ts", false],
    ]);
    const selected = safeSelection(preview);
    expect([...selected].some((path) => path.includes(".env") || path.endsWith("/"))).toBe(false);
  });

  it("does not select a new folder it could not list, or one with too many files", async () => {
    const scene = withLocalWork(new FakeCloudAgents());
    scene.folders = {};
    const failed = await readHandoffPreview(statusOf(scene), listOf(scene));
    expect(failed.files.find((file) => file.unlisted)?.path).toBe("services/api/");
    expect(safeSelection(failed).has("services/api/")).toBe(false);
    scene.folders = { "services/api": Array.from({ length: HANDOFF_MAX_FILES + 1 }, (_, index) => ({ path: "services/api/" + index, kind: "file" as const })) };
    const huge = await readHandoffPreview(statusOf(scene), listOf(scene));
    expect(huge.files.filter((file) => file.unlisted)).toHaveLength(1);
  });

  it("knows the usual secret files and leaves templates alone", () => {
    for (const path of [".env", "a/.env.production", "prod.env", ".envrc", "id_ed25519", "certs/server.pem", "a.key", "credentials.json", "config/secrets.yml", "service-account-prod.json", "main.tfvars", "AuthKey.p8", ".npmrc"]) {
      expect(looksSecret(path), path).toBe(true);
    }
    for (const path of [".env.example", "docs/secrets.example", "src/credentialStore.ts", "src/keyboard.ts", "environment.ts"]) expect(looksSecret(path), path).toBe(false);
  });

  it("asks once more for secrets and for commits nobody listed", async () => {
    const scene = withLocalWork(new FakeCloudAgents());
    const preview = await readHandoffPreview(statusOf(scene), listOf(scene));
    const safe = safeSelection(preview);
    expect(handoffBlock(preview, safe, { secrets: false, commits: false })).toBeNull();
    expect(handoffBlock(preview, new Set([...safe, "services/api/.env"]), { secrets: false, commits: true })).toBe("secrets");
    expect(handoffBlock({ ...preview, unpushed: 2 }, safe, { secrets: false, commits: false })).toBe("commits");
    // Without an upstream, 0 proves nothing.
    scene.pushed.clear();
    const unknown = await readHandoffPreview(statusOf(scene), listOf(scene));
    expect(unknown.unpushed).toBeNull();
    expect(handoffBlock(unknown, safe, { secrets: false, commits: false })).toBe("commits");
  });

  it("names a branch Git takes, also for a task without Latin letters", () => {
    expect(handoffBranch("Fix: the Search / index!", "ab12")).toBe("goat-handoff/fix-the-search-index-ab12");
    expect(handoffBranch("검색 색인 고치기", "ab12")).toBe("goat-handoff/work-ab12");
    expect(handoffBranch("x".repeat(300), "ab12").length).toBeLessThan(70);
  });
});

describe("the push", () => {
  const pushed = (branch: string, upstreamBranch = "origin/" + branch): GitActionResult =>
    ({ action: "push", branch: { status: "created" }, commit: { status: "created" }, push: { status: "pushed", branch, upstreamBranch }, pr: { status: "skipped_not_requested" } }) as GitActionResult;
  const plan = { branch: "goat-handoff/x-1", paths: new Set(["a.ts", "new/b.ts"]), message: "m", remoteName: "origin" };
  const setup = (refName: string, files: string[], result = pushed(plan.branch)) => {
    const port = {
      status: vi.fn(async () => ({ refName, workingTree: { files: files.map((path) => ({ path, insertions: 1, deletions: 0 })) } }) as unknown as GitStatusResult),
      createBranch: vi.fn(async () => {}), commitAndPush: vi.fn(async () => result), push: vi.fn(async () => result), checkout: vi.fn(async () => {}), list: vi.fn(async () => []),
    } satisfies HandoffPort;
    return port;
  };

  it("commits only the files a person chose, by name, on a new branch", async () => {
    const port = setup("main", ["a.ts", ".env", "new/"]);
    await pushHandoff(port, plan);
    expect(port.commitAndPush).toHaveBeenCalledExactlyOnceWith({ branch: plan.branch, newBranch: true, paths: ["a.ts", "new/b.ts"], message: "m" });
  });

  it("goes on from the branch after a hook refused the commit", async () => {
    const port = setup(plan.branch, ["a.ts", "new/"]);
    await pushHandoff(port, plan);
    expect(port.commitAndPush).toHaveBeenCalledWith(expect.objectContaining({ newBranch: false }));
  });

  it("only pushes when the commit is already there", async () => {
    const port = setup(plan.branch, [".env"]);
    await pushHandoff(port, plan);
    expect(port.commitAndPush).not.toHaveBeenCalled();
    expect(port.createBranch).not.toHaveBeenCalled();
    expect(port.push).toHaveBeenCalledOnce();
  });

  it("makes the branch first for commits without changed files", async () => {
    const port = setup("main", []);
    await pushHandoff(port, plan);
    expect(port.createBranch).toHaveBeenCalledExactlyOnceWith(plan.branch);
    expect(port.push).toHaveBeenCalledOnce();
  });

  it("does not count a push to another remote or another branch", async () => {
    await expect(pushHandoff(setup("main", ["a.ts"], pushed(plan.branch, "fork/" + plan.branch)), plan)).rejects.toBeInstanceOf(HandoffRemoteError);
    expect(branchIsOnRemote(pushed("main"), plan.branch, "origin")).toBe(false);
    expect(branchIsOnRemote({ push: { status: "failed", branch: plan.branch, upstreamBranch: "origin/" + plan.branch } }, plan.branch, "origin")).toBe(false);
    expect(branchIsOnRemote({ push: { status: "skipped_up_to_date", branch: plan.branch, upstreamBranch: "origin/" + plan.branch } }, plan.branch, "origin")).toBe(true);
  });
});
