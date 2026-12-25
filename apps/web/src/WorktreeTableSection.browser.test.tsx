import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostProvider, loadHostFromLocation } from "./host/HostProvider";
import { loadWebLocale, setWebLocaleForTest, webT } from "./i18n/index";
import type { FakeHost } from "./host/fakeHost";
import { WorktreeTableSection } from "./settings/storage/WorktreeTableSection";
import { removalDescription } from "./WorktreeTableSection";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
for (const theme of ["light", "dark"] as const) {
  it(`${theme}: shows the inventory and handles removal, restore and refresh`, async () => {
    await page.viewport(1200, 1000);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    const previous = location.href;
    history.replaceState(null, "", "?fake=worktree-inventory");
    const value = await loadHostFromLocation();
    const host = document.createElement("div");
    host.style.cssText = `width:900px;padding:24px;background:${theme === "dark" ? "#1a1a1a" : "#fff"}`;
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<HostProvider value={value}><WorktreeTableSection /></HostProvider>));
      await expect.poll(() => host.textContent).toContain(webT("settings.storage.worktrees.title"));
      for (const text of ["Main checkout", "Set by hand", "Missing", "Busy", "2 uncommitted", "1 unpushed", "Inactive for 30 days", "Snapshots", "Missing worktree"]) expect(host.textContent).toContain(text);
      const row = (path: string) => host.querySelector<HTMLElement>(`[data-worktree-path="${path}"]`);
      expect(row("/demo/project/missing")?.textContent).toContain("Missing worktree · –");
      expect(row("/demo/project/missing")?.textContent).not.toContain("yesterday");
      expect(row("/demo/project/missing")?.textContent).not.toContain("Inactive for 30 days");
      const main = row("/demo/project");
      expect(main?.textContent).not.toContain("Remove");
      await page.screenshot({ element: host, path: `../../../.vitest/worktree-table-${theme}.png` });
      const fake = (window as Window & { __goat2Fake?: FakeHost }).__goat2Fake;
      if (!fake) throw new Error("Missing fake host");
      const reads = () => fake.received.filter(frame => frame.type === "list_worktrees").length;
      const before = reads();
      await userEvent.click(page.getByRole("button", { name: "Refresh" }));
      await expect.poll(reads).toBeGreaterThan(before);
      const clean = row("/demo/project/clean");
      // P5-09: build output, the .dSYM warning past 50 bundles, and the clean action with its confirmation.
      expect(clean?.querySelector("[data-build-output]")?.textContent).toBe("Build output 3.00 GB · target/, node_modules/");
      expect(clean?.querySelector("[data-dsym-warning]")?.textContent).toBe("64 .dSYM bundles");
      expect(clean?.textContent).toContain("More than 50 .dSYM bundles");
      expect(row("/demo/project/dirty")?.querySelector("[data-build-output]")?.textContent).toBe("Build output – · node_modules/");
      expect(row("/demo/project/dirty")?.querySelector("[data-dsym-warning]")).toBeNull();
      expect(row("/demo/project/busy")?.querySelector("[data-clean-build]"), "a busy worktree offers no clean").toBeNull();
      expect(main?.querySelector("[data-clean-build]")).toBeNull();
      const cleanBuild = clean?.querySelector<HTMLButtonElement>("[data-clean-build]");
      if (!cleanBuild) throw new Error("Missing clean build output");
      await userEvent.click(cleanBuild);
      await expect.element(page.getByRole("alertdialog").getByText("Remove build output?")).toBeVisible();
      await expect.element(page.getByRole("alertdialog").getByText("target/, node_modules/ in /demo/project/clean will be deleted", { exact: false })).toBeVisible();
      await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }));
      expect(fake.received.some(frame => frame.type === "clean_worktree_build_artifacts"), "cancel sends nothing").toBe(false);
      await userEvent.click(cleanBuild);
      await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Remove build output" }));
      await expect.poll(() => row("/demo/project/clean")?.querySelector("[role=status]")?.textContent).toBe("Build output removed, 3.00 GB freed");
      expect(fake.received.filter(frame => frame.type === "clean_worktree_build_artifacts").map(frame => frame.path)).toEqual(["/demo/project/clean"]);
      await expect.poll(() => row("/demo/project/clean")?.querySelector("[data-clean-build]")).toBeNull();
      expect(row("/demo/project/clean")?.querySelector("[data-dsym-warning]")).toBeNull();
      const cleanRemove = row("/demo/project/clean")?.querySelector<HTMLButtonElement>("button");
      if (!cleanRemove) throw new Error("Missing clean removal");
      await userEvent.click(cleanRemove);
      await expect.element(page.getByRole("alertdialog")).toBeVisible();
      // Plain removal wording (lane F review): not v1's thread-delete "Delete the worktree too?".
      await expect.element(page.getByRole("alertdialog").getByText("Remove worktree?")).toBeVisible();
      await expect.element(page.getByRole("alertdialog").getByText("Branches and thread history are kept.", { exact: false })).toBeVisible();
      // goat2-host moves the folder to <data dir>/trash/worktrees and keeps a restorable snapshot (P5-W 1d5eb272e0f); v1 WorktreeCleanupPreviewPanel.tsx:44 wording.
      await expect.element(page.getByRole("alertdialog").getByText("moves to GOAT's trash folder", { exact: false })).toBeVisible();
      await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Remove", exact: true }));
      await expect.poll(() => row("/demo/project/clean")).toBeNull();
      const dirtyRemove = row("/demo/project/dirty")?.querySelector<HTMLButtonElement>("button");
      if (!dirtyRemove) throw new Error("Missing dirty removal");
      await userEvent.click(dirtyRemove);
      await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Remove", exact: true }));
      await expect.element(page.getByRole("alertdialog").getByText("2 uncommitted changes", { exact: false })).toBeVisible();
      await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Remove anyway" }));
      await expect.poll(() => row("/demo/project/dirty")).toBeNull();
      const missingRestore = row("/demo/project/missing")?.querySelector<HTMLButtonElement>("button");
      if (!missingRestore) throw new Error("Missing restore");
      await userEvent.click(missingRestore);
      await expect.poll(() => fake.received.some(frame => frame.type === "restore_thread_workspace" && frame.threadId === "t-missing" && frame.mode === "restore")).toBe(true);
      await expect.poll(() => row("/demo/project/missing")?.querySelector("button")?.textContent).toBe("Remove");
    } finally {
      await act(async () => root.unmount()); host.remove(); value.client.close();
      history.replaceState(null, "", previous); document.documentElement.classList.remove("dark"); document.documentElement.style.colorScheme = "";
    }
  });
}
it("the second warning opens on Cancel, so Enter twice removes nothing that is not committed", async () => {
  const previous = location.href; history.replaceState(null, "", "?fake=worktree-inventory");
  const value = await loadHostFromLocation(); const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  try {
    await act(async () => root.render(<HostProvider value={value}><WorktreeTableSection /></HostProvider>));
    const removeButton = () => [...(host.querySelector('[data-worktree-path="/demo/project/manual"]')?.querySelectorAll("button") ?? [])].find(button => button.textContent === "Remove");
    await expect.poll(removeButton).toBeDefined();
    removeButton()!.focus();
    await userEvent.keyboard("{Enter}");
    await expect.element(page.getByRole("alertdialog").getByText("Remove worktree?")).toBeVisible();
    await expect.poll(() => document.activeElement?.textContent).toBe("Cancel");
    await userEvent.keyboard("{Tab}");
    await expect.poll(() => document.activeElement?.textContent).toBe("Remove");
    await userEvent.keyboard("{Enter}");
    await expect.element(page.getByRole("alertdialog").getByText("Remove anyway?")).toBeVisible();
    await expect.poll(() => document.activeElement?.textContent).toBe("Cancel");
    await userEvent.keyboard("{Enter}");
    await expect.poll(() => document.querySelector('[role="alertdialog"]')).toBeNull();
    expect(host.querySelector('[data-worktree-path="/demo/project/manual"]')).not.toBeNull();
    const fake = (window as Window & { __goat2Fake?: FakeHost }).__goat2Fake;
    expect(fake?.received.filter(frame => frame.type === "remove_worktree" && frame.force === true)).toEqual([]);
  } finally { await act(async () => root.unmount()); host.remove(); value.client.close(); history.replaceState(null, "", previous); }
});
it("renders no section when inventory is unavailable", async () => {
  const previous = location.href; history.replaceState(null, "", "?fake=demo");
  const value = await loadHostFromLocation(); const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  try {
    await act(async () => root.render(<HostProvider value={value}><WorktreeTableSection /></HostProvider>));
    const fake = (window as Window & { __goat2Fake?: FakeHost }).__goat2Fake;
    if (!fake) throw new Error("Missing fake host");
    await expect.poll(() => fake.received.some(frame => frame.type === "list_worktrees")).toBe(true);
    expect(host.textContent).toBe("");
  } finally { await act(async () => root.unmount()); host.remove(); value.client.close(); history.replaceState(null, "", previous); }
});
it("hides all removal controls when the host does not serve removal", async () => {
  const previous = location.href; history.replaceState(null, "", "?fake=worktree-inventory-no-remove");
  const value = await loadHostFromLocation(); const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  try {
    await act(async () => root.render(<HostProvider value={value}><WorktreeTableSection /></HostProvider>));
    await expect.poll(() => host.querySelector('[data-worktree-path="/demo/project/clean"] button')).not.toBeNull();
    const button = host.querySelector<HTMLButtonElement>('[data-worktree-path="/demo/project/clean"] button');
    if (!button) throw new Error("Missing removal control");
    await userEvent.click(button);
    await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Remove", exact: true }));
    await expect.poll(() => host.textContent).toContain("Removing worktrees is not available on this host yet.");
    expect([...host.querySelectorAll("button")].some(item => item.textContent === "Remove")).toBe(false);
    expect(host.querySelector('[role="alert"]')).toBeNull();
  } finally { await act(async () => root.unmount()); host.remove(); value.client.close(); history.replaceState(null, "", previous); }
});
it("shows the inventory in Korean", async () => {
  const previous = location.href; history.replaceState(null, "", "?fake=worktree-inventory");
  setWebLocaleForTest("ko"); await loadWebLocale("ko");
  const value = await loadHostFromLocation(); const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  try {
    await act(async () => root.render(<HostProvider value={value}><WorktreeTableSection /></HostProvider>));
    await expect.poll(() => host.textContent).toContain(webT("settings.storage.worktrees.title"));
    for (const text of ["메인 체크아웃", "직접 설정", "커밋 안 됨 2개", "푸시 안 됨 1개", "스냅샷"]) expect(host.textContent).toContain(text);
  } finally { await act(async () => root.unmount()); host.remove(); value.client.close(); history.replaceState(null, "", previous); setWebLocaleForTest(null); }
});
for (const theme of ["light", "dark"] as const) {
  it(`${theme}: removal confirmations promise thread restore only for a worktree a thread uses (#5739)`, async () => {
    await page.viewport(1200, 1000);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    const previous = location.href;
    history.replaceState(null, "", "?fake=worktree-inventory");
    const value = await loadHostFromLocation();
    const host = document.createElement("div");
    host.style.cssText = `width:900px;padding:24px;background:${theme === "dark" ? "#1a1a1a" : "#fff"}`;
    document.body.append(host);
    const root = createRoot(host);
    // The first question may still be fading out behind the second.
    const dialog = () => [...document.querySelectorAll('[role="alertdialog"]')].at(-1)?.textContent ?? "";
    const remove = (path: string) => [...(host.querySelector(`[data-worktree-path="${path}"]`)?.querySelectorAll("button") ?? [])].find(button => button.textContent === "Remove");
    const open = async (path: string) => {
      const button = remove(path);
      if (!button) throw new Error(`Missing removal of ${path}`);
      await userEvent.click(button);
      await expect.element(page.getByRole("alertdialog")).toBeVisible();
    };
    const cancel = async () => {
      await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }));
      await expect.poll(() => document.querySelector('[role="alertdialog"]')).toBeNull();
    };
    const threadRestore = "from its thread. ";
    try {
      await act(async () => root.render(<HostProvider value={value}><WorktreeTableSection /></HostProvider>));
      await expect.poll(() => host.querySelector('[data-worktree-path="/demo/project/manual"]')?.textContent).toContain("No linked threads");
      // No thread uses /demo/project/manual (3 uncommitted, set by hand): both steps name the Git ref, never a thread.
      await open("/demo/project/manual");
      expect(dialog()).toContain(webT("settings.storage.worktrees.confirmDescriptionNoThread", { path: "/demo/project/manual" }));
      expect(dialog()).not.toContain(threadRestore);
      await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Remove", exact: true }));
      await expect.element(page.getByRole("alertdialog").getByText("Remove anyway?")).toBeVisible();
      expect(dialog()).toContain(webT("settings.storage.worktrees.confirmDirtyCountNoThread", { count: 3 }));
      expect(dialog()).toContain("refs/goat/snapshots/");
      expect(dialog()).not.toContain("you can restore");
      await page.screenshot({ path: `../../../.vitest/worktree-unlinked-dirty-${theme}.png` });
      await cancel();
      // A thread uses /demo/project/dirty: its copy still offers restore from the thread.
      await open("/demo/project/dirty");
      expect(dialog()).toContain(webT("common.storageWorktreesConfirmDescription", { path: "/demo/project/dirty" }));
      await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Remove", exact: true }));
      await expect.element(page.getByRole("alertdialog").getByText("Remove anyway?")).toBeVisible();
      expect(dialog()).toContain(webT("settings.storage.worktrees.confirmDirtyCount", { count: 2 }));
      await cancel();
      // A missing worktree has no folder to move or snapshot: only git's entry goes.
      await open("/demo/project/missing");
      expect(dialog()).toContain(webT("settings.storage.worktrees.confirmMissing", { path: "/demo/project/missing" }));
      expect(dialog()).not.toContain("trash");
      await cancel();
      const fake = (window as Window & { __goat2Fake?: FakeHost }).__goat2Fake;
      expect(fake?.received.filter(frame => frame.type === "remove_worktree" && frame.force === true), "cancel sends no forced removal").toEqual([]);
    } finally {
      await act(async () => root.unmount()); host.remove(); value.client.close();
      history.replaceState(null, "", previous); document.documentElement.classList.remove("dark"); document.documentElement.style.colorScheme = "";
    }
  });
}
it("picks removal copy that matches what the host does for each kind of worktree (#5739)", () => {
  const t = webT as never;
  const base = { path: "/repo/wt", repository: "/repo", branch: "wt", main: false, missing: false, managed: true, threads: [], dirtyCount: 0, aheadCount: 0, projectId: "p", sizeBytes: 1, lastUsedAt: null, cleanup: null };
  const thread = { threadId: "t-1", title: "Work", status: "idle", archived: false, busy: false };
  const row = (patch: Record<string, unknown>) => ({ ...base, ...patch }) as never;
  const key = (k: string, params?: Record<string, unknown>) => webT(k as never, params as never);
  // A missing folder: no move and no snapshot in either step; the forced step warns that unheld commits are not saved.
  expect(removalDescription(row({ missing: true, dirtyCount: null, threads: [thread] }), false, t)).toBe(key("settings.storage.worktrees.confirmMissing", { path: "/repo/wt" }));
  expect(removalDescription(row({ missing: true, dirtyCount: null, aheadCount: 2 }), true, t)).toBe(key("settings.storage.worktrees.confirmMissingUnsaved", { path: "/repo/wt" }));
  // Refused with no uncommitted change: the commits no branch or remote holds, never "0 uncommitted changes".
  expect(removalDescription(row({ aheadCount: 1, threads: [thread] }), true, t)).toBe(key("settings.storage.worktrees.confirmUnheldCommits"));
  expect(removalDescription(row({ aheadCount: 1 }), true, t)).toBe(key("settings.storage.worktrees.confirmUnheldCommitsNoThread"));
  expect(removalDescription(row({ dirtyCount: 2 }), true, t)).toBe(key("settings.storage.worktrees.confirmDirtyCountNoThread", { count: 2 }));
  expect(removalDescription(row({ dirtyCount: 2, threads: [thread] }), true, t)).toBe(key("settings.storage.worktrees.confirmDirtyCount", { count: 2 }));
});
