import { describe, expect, it, vi } from "vitest";
import type { GitActionResult, GitStatusResult, WorkspaceEntry } from "@goat2/contracts-rs";
import { FakeCloudAgents, withLocalWork } from "../host/fakeCloudAgents.ts";
import { oneAtATime } from "./oneAtATime.ts";
import { branchIsOnRemote, handoffBlock, handoffBranch, HandoffChangedError, HandoffMissedError, HandoffRemoteError, HandoffStepError, hasLocalWork, type HandoffPreview, HANDOFF_MAX_FILES, looksSecret, pushAgain, pushHandoff, readHandoffPreview, resumeAfter, safeSelection, type HandoffPort } from "./cloudHandoff.ts";

const statusOf = (scene: FakeCloudAgents): GitStatusResult => {
  const answer = scene.answer({ type: "git_status", reqId: "r", clientRequestId: "c", cwd: "/repo" });
  if (!answer?.value?.gitStatus) throw new Error("no status");
  return answer.value.gitStatus;
};
const listOf = (scene: FakeCloudAgents) => async (folder: string): Promise<ReadonlyArray<WorkspaceEntry>> => {
  const entries = scene.entriesOf(folder);
  if (!entries) throw new Error("no folder " + folder);
  return entries;
};

describe("what leaves this machine", () => {
  it("lists a new folder file by file, so a secret inside it is seen", async () => {
    const scene = withLocalWork(new FakeCloudAgents());
    const preview = await readHandoffPreview(statusOf(scene), listOf(scene), "origin");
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
    scene.entriesOf = (folder) => (folder.startsWith("services/api") ? null : FakeCloudAgents.prototype.entriesOf.call(scene, folder));
    const failed = await readHandoffPreview(statusOf(scene), listOf(scene), "origin");
    expect(failed.files.find((file) => file.unlisted)?.path).toBe("services/api/");
    expect(safeSelection(failed).has("services/api/")).toBe(false);
    scene.entriesOf = FakeCloudAgents.prototype.entriesOf;
    scene.folders = { "services/api": Array.from({ length: HANDOFF_MAX_FILES + 1 }, (_, index) => ({ path: "services/api/" + index, kind: "file" as const })) };
    const huge = await readHandoffPreview(statusOf(scene), listOf(scene), "origin");
    expect(huge.files.filter((file) => file.unlisted)).toHaveLength(1);
  });

  it("never offers a tracked file that is a folder now, because Git would add everything inside it", async () => {
    const scene = new FakeCloudAgents();
    scene.files = [{ path: "config", insertions: 0, deletions: 3 }, { path: "app/gone.ts", insertions: 0, deletions: 9 }, { path: "Keys", insertions: 0, deletions: 1 }];
    scene.folders = {
      "": [{ path: "config", kind: "directory" }, { path: "app", kind: "directory" }, { path: "keys", kind: "directory" }], app: [{ path: "app/other.ts", kind: "file" }],
      config: [{ path: "config/.env", kind: "file" }, { path: "config/app.json", kind: "file" }],
    };
    const preview = await readHandoffPreview(statusOf(scene), listOf(scene), "origin");
    // On a disk that ignores case, "Keys" names the folder "keys" too.
    expect(preview.files.filter((file) => file.unlisted).map((file) => file.path).sort()).toEqual(["Keys", "config"]);
    expect([...safeSelection(preview)]).toEqual(["app/gone.ts"]);
  });

  it("does not offer a file when it cannot tell whether it is a folder now", async () => {
    const scene = new FakeCloudAgents();
    scene.files = [{ path: "a/config", insertions: 0, deletions: 3 }];
    const list = async (folder: string): Promise<ReadonlyArray<WorkspaceEntry>> => { if (folder === "") return [{ path: "a", kind: "directory" }]; throw new Error("no permission"); };
    expect(safeSelection(await readHandoffPreview(statusOf(scene), list, "origin")).size).toBe(0);
  });

  it("does not trust a count against another remote or a local branch", async () => {
    const scene = new FakeCloudAgents();
    for (const remote of ["fork", "origin2"]) {
      scene.upstreamRemote = remote;
      const status = statusOf(scene);
      expect((await readHandoffPreview(status, listOf(scene), "origin")).unpushed, remote).toBeNull();
      expect(hasLocalWork(status, "origin"), remote).toBe(true);
    }
    const local = { ...statusOf(scene), upstreamRef: "main" };
    expect((await readHandoffPreview(local, listOf(scene), "origin")).unpushed).toBeNull();
    scene.upstreamRemote = "origin";
    expect(hasLocalWork(statusOf(scene), "origin")).toBe(false);
  });

  it("knows the usual secret files and leaves templates alone", () => {
    for (const path of [".env", "a/.env.production", "prod.env", ".envrc", "id_ed25519", "certs/server.pem", "a.key", "credentials.json", "config/secrets.yml", "service-account-prod.json", "main.tfvars", "AuthKey.p8", ".npmrc"]) {
      expect(looksSecret(path), path).toBe(true);
    }
    for (const path of [".env.example", "docs/secrets.example", "src/credentialStore.ts", "src/keyboard.ts", "environment.ts"]) expect(looksSecret(path), path).toBe(false);
  });

  it("asks once more for secrets and for commits nobody listed", async () => {
    const scene = withLocalWork(new FakeCloudAgents());
    const preview = await readHandoffPreview(statusOf(scene), listOf(scene), "origin");
    const safe = safeSelection(preview);
    expect(handoffBlock(preview, safe, { secrets: false, commits: false })).toBeNull();
    expect(handoffBlock(preview, new Set([...safe, "services/api/.env"]), { secrets: false, commits: true })).toBe("secrets");
    expect(handoffBlock({ ...preview, unpushed: 2 }, safe, { secrets: false, commits: false })).toBe("commits");
    // Without an upstream, 0 proves nothing.
    scene.pushed.clear();
    const unknown = await readHandoffPreview(statusOf(scene), listOf(scene), "origin");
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
  const seen: HandoffPreview = { from: "main", files: [], unpushed: 0, aheadOfDefault: 0 };
  interface Folder { refName: string; files: string[]; ahead?: number; aheadOfDefault?: number }
  /** The folder, and what each commit leaves of it. */
  const setup = (folder: Folder, result = pushed(plan.branch), listing: Record<string, WorkspaceEntry[]> = {}) => {
    const entries = (at: string): WorkspaceEntry[] => listing[at] ?? (at === "new" ? [{ path: "new/b.ts", kind: "file" }] : [{ path: "a.ts", kind: "file" }, { path: ".env", kind: "file" }, { path: "new", kind: "directory" }]);
    const port = {
      status: vi.fn(async () => ({
        refName: folder.refName, hasUpstream: folder.refName === "main", upstreamRef: "origin/main", aheadCount: folder.ahead ?? 0, aheadOfDefaultCount: folder.aheadOfDefault ?? 0,
        workingTree: { files: folder.files.map((path) => ({ path, insertions: 1, deletions: 0 })) },
      }) as unknown as GitStatusResult),
      createBranch: vi.fn(async () => "c1"),
      commitAndPush: vi.fn(async (input: { readonly paths: ReadonlyArray<string> }) => { folder.files = folder.files.filter((file) => !input.paths.some((path) => path === file || (file.endsWith("/") && path.startsWith(file)))); return result; }),
      push: vi.fn(async () => result), checkout: vi.fn(async () => "c1"), list: vi.fn(async (at: string) => entries(at)),
    } satisfies HandoffPort;
    return port;
  };

  it("commits only the files a person chose, by name, on a new branch", async () => {
    const port = setup({ refName: "main", files: ["a.ts", ".env", "new/"] });
    await pushHandoff(port, { ...plan, seen });
    expect(port.commitAndPush).toHaveBeenCalledExactlyOnceWith({ branch: plan.branch, paths: ["a.ts", "new/b.ts"], message: "m" });
    expect(port.push).not.toHaveBeenCalled();
  });

  it("makes the branch first for commits without changed files, and knows its commit when the push fails", async () => {
    const port = setup({ refName: "main", files: [] });
    await pushHandoff(port, { ...plan, paths: new Set(), seen });
    expect(port.createBranch).toHaveBeenCalledExactlyOnceWith(plan.branch);
    expect(port.push).toHaveBeenCalledOnce();
    port.push.mockRejectedValueOnce(new Error("The hook refused."));
    const error = await pushHandoff(port, { ...plan, paths: new Set(), seen }).catch((failure: unknown) => failure);
    expect(error).toMatchObject({ message: "The hook refused." });
    expect(resumeAfter(error, plan.branch)).toEqual({ branch: plan.branch, commit: "c1" });
  });

  it("pushes again only the very commit it made", async () => {
    const resume = { branch: plan.branch, commit: "c1" };
    const port = setup({ refName: plan.branch, files: [".env"] });
    await pushAgain(port, resume, "origin");
    expect(port.push).toHaveBeenCalledOnce();
    expect(port.commitAndPush).not.toHaveBeenCalled();
    port.checkout.mockResolvedValueOnce("c2");
    await expect(pushAgain(port, resume, "origin")).rejects.toBeInstanceOf(HandoffChangedError);
    // On another branch it does not even move the folder.
    const elsewhere = setup({ refName: "main", files: [] });
    await expect(pushAgain(elsewhere, resume, "origin")).rejects.toBeInstanceOf(HandoffChangedError);
    expect(elsewhere.checkout).not.toHaveBeenCalled();
    expect(elsewhere.push).not.toHaveBeenCalled();
    expect(port.push).toHaveBeenCalledOnce();
  });

  it("asks for another look after every failure whose commit is not known", () => {
    expect(resumeAfter(new HandoffStepError("The hook refused.", null), plan.branch)).toBeNull();
    expect(resumeAfter(new HandoffChangedError(), plan.branch)).toBeNull();
    expect(resumeAfter(new HandoffMissedError(["a.ts"]), plan.branch)).toBeNull();
    expect(resumeAfter(new Error("lost"), plan.branch)).toBeNull();
  });

  it.each<[string, Folder, Record<string, WorkspaceEntry[]>]>([
    ["a new commit", { refName: "main", files: ["a.ts", "new/"], ahead: 1 }, {}],
    ["another branch", { refName: "feature", files: ["a.ts", "new/"] }, {}],
    ["a chosen file that is gone", { refName: "main", files: ["a.ts"] }, {}],
    ["a chosen file that is a folder now", { refName: "main", files: ["a.ts", "new/"] }, { "": [{ path: "a.ts", kind: "directory" }, { path: "new", kind: "directory" }] }],
    ["a step nobody heard the end of", { refName: plan.branch, files: ["a.ts", "new/"] }, {}],
  ])("writes nothing after %s, because nobody saw that", async (_name, folder, listing) => {
    const port = setup(folder, undefined, listing);
    await expect(pushHandoff(port, { ...plan, seen })).rejects.toBeInstanceOf(HandoffChangedError);
    for (const write of [port.commitAndPush, port.push, port.createBranch]) expect(write).not.toHaveBeenCalled();
  });

  it("says so when Git left a chosen file out, as in a repository inside the folder", async () => {
    const port = setup({ refName: "main", files: ["a.ts", "new/"] });
    port.commitAndPush.mockImplementation(async () => pushed(plan.branch));
    await expect(pushHandoff(port, { ...plan, seen })).rejects.toMatchObject({ paths: ["new/b.ts"] });
    port.commitAndPush.mockImplementation(async () => ({ ...pushed(plan.branch), commit: { status: "skipped_no_changes" } }));
    await expect(pushHandoff(port, { ...plan, seen })).rejects.toBeInstanceOf(HandoffMissedError);
  });

  it("does not count a push to another remote or another branch", async () => {
    await expect(pushHandoff(setup({ refName: "main", files: ["a.ts", "new/"] }, pushed(plan.branch, "fork/" + plan.branch)), { ...plan, seen })).rejects.toBeInstanceOf(HandoffRemoteError);
    expect(branchIsOnRemote(pushed("main"), plan.branch, "origin")).toBe(false);
    expect(branchIsOnRemote({ push: { status: "failed", branch: plan.branch, upstreamBranch: "origin/" + plan.branch } }, plan.branch, "origin")).toBe(false);
    expect(branchIsOnRemote({ push: { status: "skipped_up_to_date", branch: plan.branch, upstreamBranch: "origin/" + plan.branch } }, plan.branch, "origin")).toBe(true);
  });
});

it("turns a step away while another one runs, and takes the next one after it, also after a failure", async () => {
  const alone = oneAtATime();
  let finish = () => {};
  const first = alone(() => new Promise<void>((resolve) => { finish = resolve; }));
  const second = vi.fn(async () => {});
  expect(await alone(second)).toBe(false);
  expect(second).not.toHaveBeenCalled();
  finish();
  expect(await first).toBe(true);
  await expect(alone(() => Promise.reject(new Error("no")))).rejects.toThrow("no");
  expect(await alone(second)).toBe(true);
});
