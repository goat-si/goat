import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { FakeHost } from "./host/fakeHost";
import { demoWorld } from "./host/demoWorld";
import { HostClient } from "./host/client";
import { HostProvider } from "./host/HostProvider";
import { memoryStorage } from "./host/outbox";
import { WorktreeSettingsSection } from "./settings/storage/WorktreeSettingsSection";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
for (const theme of ["light", "dark"] as const) {
  it(`${theme}: renders and saves the host's worktree settings`, async () => {
    await page.viewport(1000, 800);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    const fake = new FakeHost(demoWorld());
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const host = document.createElement("div");
    host.style.width = "800px";
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><WorktreeSettingsSection /></HostProvider>));
      await expect.poll(() => host.textContent).toContain("Keep the most recently used worktrees");
      const archive = host.querySelector<HTMLButtonElement>('[role="switch"][aria-label="Clean up when a thread is archived"]');
      const recent = host.querySelector<HTMLInputElement>('input[aria-label="Keep the most recently used worktrees in worktrees"]');
      expect(archive?.getAttribute("aria-checked")).toBe("true");
      expect(recent?.value).toBe("15");
      await page.screenshot({ element: host, path: `../../../.vitest/worktree-storage-${theme}.png` });
      if (!archive || !recent) throw new Error("Missing worktree controls");
      await userEvent.click(archive);
      await expect.poll(() => archive.getAttribute("aria-checked")).toBe("false");
      await expect.poll(() => fake.received.some((frame) => frame.type === "update_settings" && JSON.stringify(frame.storageCleanup) === JSON.stringify({ worktreeOnArchive: false }))).toBe(true);
      await userEvent.clear(recent);
      await userEvent.fill(recent, "20");
      await userEvent.keyboard("{Enter}");
      await expect.poll(() => fake.received.some((frame) => frame.type === "update_settings" && JSON.stringify(frame.storageCleanup) === JSON.stringify({ worktreeKeepRecent: 20 }))).toBe(true);
      await expect.poll(() => recent.value).toBe("20");
    } finally {
      await act(async () => root.unmount());
      host.remove(); client.close();
      document.documentElement.classList.remove("dark");
      document.documentElement.style.colorScheme = "";
    }
  });
}

it("leaves the section out when the host's storageCleanup cannot be read (never throws)", async () => {
  const fake = new FakeHost(demoWorld());
  // A newer host's value this client cannot decode.
  (fake as unknown as { settings: { storageCleanup: unknown } }).settings.storageCleanup = { worktreeKeepRecent: "lots" };
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><p>other settings</p><WorktreeSettingsSection /></HostProvider>));
    await expect.poll(() => fake.received.some((frame) => frame.type === "subscribe_settings")).toBe(true);
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(host.textContent).toContain("other settings");
    expect(host.textContent).not.toContain("Keep the most recently used worktrees");
  } finally {
    await act(async () => root.unmount());
    host.remove(); client.close();
  }
});

it("keeps worktrees with local changes: shows the host value and saves the choice (v1 StorageSettings.tsx:707-750)", async () => {
  const fake = new FakeHost(demoWorld());
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const host = document.createElement("div");
  host.style.width = "800px";
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><WorktreeSettingsSection /></HostProvider>));
    await expect.poll(() => host.textContent).toContain("Keep worktrees with local changes");
    expect(host.textContent).toContain("Uncommitted changes");
    expect(host.textContent).toContain("Keeps edits and untracked files unless snapshots are enabled.");
    await userEvent.click(page.getByRole("combobox", { name: "Keep worktrees with local changes" }));
    await userEvent.click(page.getByRole("option", { name: "Edited tracked files" }));
    await expect.poll(() => fake.received.some((frame) => frame.type === "update_settings" && JSON.stringify(frame.storageCleanup) === JSON.stringify({ worktreeKeepWhen: "tracked-changes" }))).toBe(true);
    await expect.poll(() => host.textContent).toContain("Deletes untracked and ignored files, including .env.");
  } finally {
    await act(async () => root.unmount());
    host.remove(); client.close();
  }
});

it("a rule switched on says it is not on yet, stays that way when the focus leaves, and Save turns it on", async () => {
  const fake = new FakeHost(demoWorld());
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const host = document.createElement("div");
  host.style.width = "800px";
  document.body.append(host);
  const root = createRoot(host);
  const saved = () => fake.received.flatMap((frame) => frame.type === "update_settings" && frame.storageCleanup ? [JSON.stringify(frame.storageCleanup)] : []);
  try {
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><WorktreeSettingsSection /></HostProvider>));
    await expect.element(page.getByRole("switch", { name: "Delete settled worktrees" })).toBeVisible();
    await userEvent.click(page.getByRole("switch", { name: "Delete settled worktrees" }));
    await expect.element(page.getByText("Not on until you save")).toBeVisible();
    // Elsewhere on the page: the draft neither saves itself nor goes back to off without a word.
    await userEvent.click(page.getByText("Keep the most recently used worktrees").first());
    await expect.element(page.getByText("Not on until you save")).toBeVisible();
    expect(saved()).toEqual([]);
    await userEvent.fill(page.getByRole("textbox", { name: "Delete settled worktrees in days" }), "5");
    await userEvent.click(page.getByRole("button", { name: "Save" }));
    await expect.poll(saved).toEqual([JSON.stringify({ worktreeSettledAfterDays: 5 })]);
    await expect.poll(() => host.querySelector("[data-retention-unsaved]")).toBeNull();
  } finally {
    await act(async () => root.unmount());
    host.remove(); client.close();
  }
});
