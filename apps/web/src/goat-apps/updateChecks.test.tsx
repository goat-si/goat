// discipline-allow: test-bloat-ratio one suite walks the store, the cards, the dialogs and the import together, whose code is in files of other names
// @vitest-environment jsdom
import { act, createElement, Fragment } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createTestDom } from "../test/virtualListLayout.ts";
import { setAppsHttpTransportForTest } from "./appsApi.ts";
import { AppsCatalog } from "./AppsCatalog.tsx";
import { AppUpdateLine, CheckAllForUpdates } from "./AppUpdateLine.tsx";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import { GitHubImportModal } from "./GitHubImportModal.tsx";
import { goatAppsStore, useGoatAppsState } from "./GoatAppsStore.ts";
import { ReleaseUpdateDialog } from "./ReleaseUpdateDialog.tsx";
import { ensureUpdatesChecked, marksUpdating, useUpdateChecks } from "./updateChecks.ts";

/** Runs while the open pages store what was done in them last. */
const whileStoring = vi.hoisted(() => vi.fn());
vi.mock("./appPages.ts", async (original) => {
  const real = await original<typeof import("./appPages.ts")>();
  const storesBeforeChange: typeof real.storesBeforeChange = (...args) => {
    whileStoring();
    return real.storesBeforeChange(...args);
  };
  return { ...real, storesBeforeChange };
});

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const { cleanup, render } = createTestDom();

const repoUrl = "https://github.com/example/notes";
const manifest = { ...OFFICIAL_APPS_CATALOG[0].manifest, id: "notes", slug: "notes", name: "Notes", version: "1.0.0" };
const installed = {
  manifest, permissions: manifest.permissions, bundleId: "one", revision: 1, installedAtMs: 1, updatedAtMs: 1,
  source: { kind: "github_release", repoUrl, releaseTag: "v1.0.0", assetName: "notes-v1.0.0.zip", assetSha256: "a".repeat(64) },
};
const next = { tag: "v1.1.0", assetName: "notes-v1.1.0.zip", assetSha256: "b".repeat(64) };
const diff = {
  id: "seen", fromVersion: "1.0.0", toVersion: "1.1.0", isDowngrade: false, addedPermissions: [], addedTools: ["wipe_notes"], changedTools: [],
  removedTools: [], addedNetworkOrigins: ["https://api.example.com"], sidecarChanged: false, revokesOwnerAgents: true, pausedGrants: ["localAgent", "bots"],
};
const updated = { ...installed, bundleId: "two", revision: 2, source: { ...installed.source, releaseTag: next.tag, assetName: next.assetName, assetSha256: next.assetSha256 } };
const preview = { manifest: { ...manifest, version: "1.1.0" }, releaseTag: next.tag, ...next, bundleId: "two", updateDiff: diff };

let answers: Record<string, unknown>;
let calls: [string, unknown][];
const callsOf = (method: string) => calls.filter(([each]) => each === method).map(([, body]) => body);

beforeEach(async () => {
  calls = [];
  whileStoring.mockReset();
  answers = {
    list: { apps: [installed], revision: 1 },
    check_updates: { checkedAtMs: 5, updates: [{ appId: "notes", state: "available", release: next }] },
    preview_release: { preview },
    update_release: { app: updated },
  };
  const fetcher = async (input: RequestInfo | URL, init?: RequestInit) => {
    const method = String(input).split("/").at(-1) ?? "";
    calls.push([method, JSON.parse(String(init?.body ?? "{}"))]);
    const answer = answers[method];
    return answer ? Response.json(answer) : Response.json({ code: "unknown_op", message: "No such request." }, { status: 404 });
  };
  setAppsHttpTransportForTest({ base: "http://127.0.0.1:4567", token: "t", fetcher: fetcher as unknown as typeof fetch });
  await goatAppsStore.refresh();
});
afterEach(() => {
  cleanup();
  goatAppsStore.reset();
  setAppsHttpTransportForTest(null);
});

function Page() {
  ensureUpdatesChecked();
  const { installed: apps, error } = useGoatAppsState();
  return createElement(Fragment, null, createElement(CheckAllForUpdates, { apps }), createElement(ReleaseUpdateDialog),
    ...apps.map((app) => createElement(AppUpdateLine, { key: app.manifest.id, app })), createElement("output", null, error));
}

const settled = () => act(async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); });
async function show() {
  const page = render(createElement(Page));
  await settled();
  return page;
}
const dialog = () => document.querySelector('[data-release-update-dialog]');
async function press(name: string, within: ParentNode = document) {
  const button = [...within.querySelectorAll("button")].find((each) => each.textContent === name);
  act(() => button!.click());
  await settled();
}

it("asks once in silence, and takes an update only after the person agreed to what it changes", async () => {
  const page = await show();
  expect(callsOf("check_updates")).toEqual([{ force: false, appIds: ["notes"] }]);
  expect(page.textContent).toContain("Version 1.1.0 is available.");
  await press("Update", page);
  const changes = [...dialog()!.querySelectorAll("[data-update-change]")].map((each) => [...each.children].map((part) => part.textContent));
  expect(changes).toEqual([
    ["Off until you turn them on again", "Local Agent, Bots"], ["New tools1", "wipe_notes"], ["New network addresses1", "https://api.example.com"],
  ]);
  await press("Cancel", dialog()!);
  expect(callsOf("update_release")).toEqual([]);

  await press("Update", page);
  answers.check_updates = { checkedAtMs: 6, updates: [{ appId: "notes", state: "current" }] };
  await press("Update", dialog()!);
  expect(callsOf("update_release")).toEqual([{ appId: "notes", ...next, bundleId: "two", updateDiffId: "seen" }]);
  const { installed: [now], agreed } = goatAppsStore.getSnapshot();
  expect([now?.source.releaseTag, agreed.get("notes")]).toEqual(["v1.1.0", 2]);
  expect(page.querySelector("[data-update-available]")).toBeNull();
  expect(callsOf("check_updates")).toHaveLength(2);
});

it("takes no file that replaced the offered one, and warns without an offer about one that replaced the installed one", async () => {
  answers.preview_release = { preview: { ...preview, assetSha256: "c".repeat(64) } };
  const page = await show();
  await press("Update", page);
  expect([dialog(), callsOf("update_release")]).toEqual([null, []]);
  expect(page.querySelector("output")?.textContent).toBe("The release changed after GOAT checked it. Check for updates again.");

  answers.check_updates = { checkedAtMs: 6, updates: [{ appId: "notes", state: "digest_changed_warning", release: { ...next, tag: "v1.0.0" } }] };
  await press("Check for updates", page);
  expect(page.querySelector('[role="alert"]')?.textContent).toContain("The file of release v1.0.0 was replaced");
  expect([...page.querySelectorAll("button")].map((each) => each.textContent)).toEqual(["Check for updates"]);
});

it("says what came of a check only to who asked, and forgets it with the version and the account it was about", async () => {
  answers.check_updates = { checkedAtMs: 5, updates: [{ appId: "notes", state: "current" }] };
  const page = await show();
  expect(page.textContent).toBe("Check for updates");
  await press("Check for updates", page);
  expect(page.textContent).toBe("No updates foundCheck for updatesUp to date");
  delete answers.check_updates;
  await press("Check for updates", page);
  expect(page.textContent).toContain("GOAT couldn’t check for updates.");

  answers.check_updates = { checkedAtMs: 7, updates: [{ appId: "notes", state: "available", release: next }] };
  await press("Check for updates", page);
  expect(page.querySelector("[data-update-available]")).not.toBeNull();
  act(() => goatAppsStore.show({ ...installed, source: { ...installed.source, kind: "github_release", assetSha256: "d".repeat(64) }, revision: 3 }));
  expect(page.querySelector("[data-update-available]")).toBeNull();
  act(() => goatAppsStore.reset());
  expect(useUpdateChecks.getState().results.size).toBe(0);
});

it("installs the catalog's release as GOAT knows it, and another file of it never", async () => {
  const [canvas] = OFFICIAL_APPS_CATALOG, { tag, assetName, assetSha256 } = canvas.release;
  const file = { tag, assetName, assetSha256, bundleId: "canvas" };
  answers.preview_release = { preview: { manifest: canvas.manifest, releaseTag: tag, ...file, assetSha256: "c".repeat(64) } };
  answers.install_release = { app: { ...installed, manifest: canvas.manifest } };
  const catalog = render(createElement(AppsCatalog, { installed: new Map() }));
  await press("Install", catalog.querySelector('[data-catalog-app="goat-canvas"]')!);
  expect(callsOf("install_release")).toEqual([]);
  answers.preview_release = { preview: { manifest: canvas.manifest, releaseTag: tag, ...file } };
  await press("Install", catalog.querySelector('[data-catalog-app="goat-canvas"]')!);
  expect(callsOf("install_release")).toEqual([{ repoUrl: canvas.repoUrl, ...file }]);
});

it("imports the latest release without a tag, updates the app that is there, and leads from a commit without a page to a release", async () => {
  let isClosed = false;
  render(createElement(Fragment, null, createElement(ReleaseUpdateDialog),
    createElement(GitHubImportModal, { initialRepoUrl: repoUrl, initialCommitSha: "e".repeat(40), onClose: () => { isClosed = true; } })));
  await settled();
  expect(document.querySelector("[data-import-use-release]")).toBeNull();
  const refused = { code: "app_page_missing", message: "this page of the app is missing: dist/index.html" };
  setAppsHttpTransportForTest({ base: "http://127.0.0.1:4567", token: "t", fetcher: (async (input: RequestInfo | URL, init?: RequestInit) => {
    const method = String(input).split("/").at(-1) ?? "";
    calls.push([method, JSON.parse(String(init?.body ?? "{}"))]);
    return method === "preview_github" ? Response.json(refused, { status: 400 }) : Response.json(answers[method]);
  }) as unknown as typeof fetch });
  await press("Preview");
  await press("Use a release");
  await press("Preview");
  expect(callsOf("preview_release")).toEqual([{ repoUrl }]);
  expect(document.querySelector("[data-preview-digest]")?.textContent).toBe(next.assetSha256);
  expect(document.querySelector("[data-preview-replaces]")?.textContent).toBe("Version 1.0.0 is installed. This replaces it with 1.1.0.");
  act(() => document.querySelector<HTMLButtonElement>("[data-confirm-import]")!.click());
  await settled();
  await press("Update", dialog()!);
  expect(callsOf("update_release")).toHaveLength(1);
  expect(isClosed).toBe(true);
});

it("changes nothing on a host that the person was not asked about", async () => {
  const page = await show();
  await press("Update", page);
  whileStoring.mockImplementation(() => {
    goatAppsStore.reset();
    marksUpdating("notes", true);
  });
  await press("Update", dialog()!);
  expect(whileStoring).toHaveBeenCalledTimes(1);
  expect(callsOf("update_release")).toEqual([]);
  expect(useUpdateChecks.getState().updating.has("notes")).toBe(true);
});

it("lets open pages store their state before the same code comes from another release", async () => {
  const same = { ...diff, addedTools: [], addedNetworkOrigins: [], revokesOwnerAgents: false, pausedGrants: [] };
  answers.preview_release = { preview: { ...preview, bundleId: "one", updateDiff: same } };
  answers.update_release = { app: { ...updated, bundleId: "one" } };
  render(createElement(GitHubImportModal, { initialRepoUrl: repoUrl, initialMode: "release", onClose: () => {} }));
  await settled();
  await press("Preview");
  act(() => document.querySelector<HTMLButtonElement>("[data-confirm-import]")!.click());
  await settled();
  expect(whileStoring).toHaveBeenCalledTimes(1);
  expect(callsOf("update_release")).toHaveLength(1);
});

it("offers the catalog's release until GitHub has a later one", async () => {
  const [canvas] = OFFICIAL_APPS_CATALOG, { id } = canvas;
  const source = { kind: "github", repoUrl: canvas.repoUrl, commitSha: canvas.formerShas[0] };
  answers.list = { apps: [{ ...installed, manifest: canvas.manifest, source }], revision: 2 };
  answers.check_updates = { checkedAtMs: 5, updates: [{ appId: id, state: "available", release: { ...next, tag: "v0.1.9" } }] };
  await goatAppsStore.refresh();
  const page = await show();
  expect(page.textContent).toContain("Version 0.2.0 is available.");
  answers.check_updates = { checkedAtMs: 6, updates: [{ appId: id, state: "available", release: { ...next, tag: "v0.10.0" } }] };
  await press("Check for updates", page);
  expect(page.textContent).toContain("Version 0.10.0 is available.");
});
