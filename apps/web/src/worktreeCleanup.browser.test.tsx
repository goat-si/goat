import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { FakeHost } from "./host/fakeHost.ts";
import { demoWorld, withWorktreeCleanup } from "./host/demoWorld.ts";
import { HostClient } from "./host/client.ts";
import { memoryStorage } from "./host/outbox.ts";
import { WORKTREE_CLEANUP_OFF } from "@goat2/contracts";
import { Goat2WorktreeCleanupPreviewPanel, installCleanupPort, installStorageCleanupSettingsWrite } from "./worktreeCleanup.tsx";
import { V1AppRootOverlay } from "./V1AppRootOverlay";

const output = "../../../.vitest/";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

for (const theme of ["light", "dark"] as const) {
  for (const action of ["Clean up now", "Turn off"] as const) {
    it(`${theme}: ${action} uses the host and removes the panel`, async () => {
      await page.viewport(1000, 700);
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      const fake = new FakeHost(withWorktreeCleanup(demoWorld(), true));
      const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
      installCleanupPort({ watch: (cb: Parameters<typeof client.watchStorageCleanup>[0]) => client.watchStorageCleanup(cb),
        respond: async (input: Parameters<NonNullable<Parameters<typeof installCleanupPort>[0]>["respond"]>[0]) => { const r = await client.respondWorktreeCleanupPreview(input); if (!r.ok) throw new Error(r.error?.message); },
      } as unknown as Parameters<typeof installCleanupPort>[0]);
      installStorageCleanupSettingsWrite(async (patch) => { const r = await client.updateStorageCleanupSettings(patch); if (!r.ok) throw new Error(r.error?.message); });
      const host = document.createElement("div");
      host.style.width = "800px";
      host.style.padding = "24px";
      host.style.background = theme === "dark" ? "#1a1a1a" : "#fff";
      document.body.append(host);
      const root = createRoot(host);
      try {
        await act(async () => root.render(<V1AppRootOverlay><Goat2WorktreeCleanupPreviewPanel /></V1AppRootOverlay>));
        await expect.poll(() => host.textContent).toContain("Cleanup starts when you confirm.");
        if (action === "Clean up now") await page.screenshot({ element: host, path: output + `panel-${theme}.png` });
        const button = [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === action);
        expect(button).toBeDefined();
        await userEvent.click(button!);
        await expect.poll(() => host.textContent).not.toContain("Worktree cleanup preview");
        const sent = fake.received as unknown as Array<Record<string, unknown>>;
        if (action === "Clean up now") expect(sent).toContainEqual(expect.objectContaining({ type: "respond_worktree_cleanup_preview", previewId: "preview-demo", response: "confirm" }));
        else expect(sent).toContainEqual(expect.objectContaining({ type: "update_settings", storageCleanup: WORKTREE_CLEANUP_OFF }));
      } finally {
        await act(async () => root.unmount());
        host.remove(); installStorageCleanupSettingsWrite(null); installCleanupPort(null); client.close();
        document.documentElement.classList.remove("dark");
        document.documentElement.style.colorScheme = "";
      }
    });
  }
}


// Lane WC: on a host with background answers the confirm is taken at once; the panel shows the run's progress from the
// host's feed, offers no second run, and goes when the run ends.
it("shows the host's cleanup progress while a background run goes", async () => {
  await page.viewport(1000, 700);
  const fake = new FakeHost(withWorktreeCleanup(demoWorld(), true));
  fake.serveCleanupRuns({ hold: true });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  installCleanupPort({ watch: (cb: Parameters<typeof client.watchStorageCleanup>[0]) => client.watchStorageCleanup(cb),
    respond: async (input: Parameters<NonNullable<Parameters<typeof installCleanupPort>[0]>["respond"]>[0]) => { const r = await client.respondWorktreeCleanupPreview(input); if (!r.ok) throw new Error(r.error?.message); },
  } as unknown as Parameters<typeof installCleanupPort>[0]);
  const host = document.createElement("div");
  host.style.width = "800px";
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(<V1AppRootOverlay><Goat2WorktreeCleanupPreviewPanel /></V1AppRootOverlay>));
    await expect.poll(() => host.textContent).toContain("Cleanup starts when you confirm.");
    const button = () => [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Clean up now" || b.textContent?.trim() === "Cleaning up…");
    await userEvent.click(button()!);
    await expect.poll(() => host.textContent).toContain("Cleaning up: 0 of 3 worktrees checked.");
    expect(button()?.textContent?.trim()).toBe("Cleaning up…");
    expect(button()?.disabled).toBe(true);
    await page.screenshot({ element: host, path: output + "panel-progress.png" });
    const sent = fake.received as unknown as Array<Record<string, unknown>>;
    expect(sent.filter((f) => f.type === "respond_worktree_cleanup_preview" && f.response === "confirm")).toEqual([
      expect.objectContaining({ previewId: "preview-demo", background: true }),
    ]);
    fake.finishCleanupRun();
    await expect.poll(() => host.textContent).not.toContain("Worktree cleanup preview");
    expect(host.textContent).not.toContain("Could not start worktree cleanup");
  } finally {
    await act(async () => root.unmount());
    host.remove(); installCleanupPort(null); client.close();
  }
});

// Owner report 2026-12-07: on a busy host "Clean up now" answers only after the whole run, past the client's command
// bound, so it showed "Could not start worktree cleanup", stayed clickable, and every click queued another run.
class SlowCleanupHost extends FakeHost {
  holding = true;
  /** Confirms the client sent (each one would start a full run on a real host). */
  confirms = 0;
  private held: Parameters<FakeHost["send"]>[0][] = [];
  override send(frame: Parameters<FakeHost["send"]>[0]) {
    if (frame.type === "respond_worktree_cleanup_preview" && frame.response === "confirm") {
      this.confirms += 1;
      if (this.holding) {
        this.held.push(frame);
        return;
      }
    }
    // A busy host does not answer this either; the test uses it to see the client's ordinary bound run out.
    if (this.holding && frame.type === "respond_worktree_cleanup_preview" && frame.response === "seen") return;
    super.send(frame);
  }
  finish() {
    this.holding = false;
    for (const frame of this.held.splice(0)) super.send(frame); // the run's answer, not a new confirm
  }
}

for (const theme of ["light", "dark"] as const) {
  it(`${theme}: a cleanup slower than the command bound shows Cleaning up, no failure, and no second run`, async () => {
    await page.viewport(1000, 700);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    const fake = new SlowCleanupHost(withWorktreeCleanup(demoWorld(), true));
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    client.commandTimeoutMs = 300; // stands in for the 15 s bound a busy host's run outlasts
    installCleanupPort({ watch: (cb: Parameters<typeof client.watchStorageCleanup>[0]) => client.watchStorageCleanup(cb),
      respond: async (input: Parameters<NonNullable<Parameters<typeof installCleanupPort>[0]>["respond"]>[0]) => { const r = await client.respondWorktreeCleanupPreview(input); if (!r.ok) throw new Error(r.error?.message); },
    } as unknown as Parameters<typeof installCleanupPort>[0]);
    const host = document.createElement("div");
    host.style.width = "800px";
    host.style.padding = "24px";
    host.style.background = theme === "dark" ? "#1a1a1a" : "#fff";
    document.body.append(host);
    const root = createRoot(host);
    const button = () => [...host.querySelectorAll("button")].find((b) => /Clean up now|Cleaning up/.test(b.textContent ?? ""));
    try {
      const render = () => act(async () => root.render(<V1AppRootOverlay><Goat2WorktreeCleanupPreviewPanel /></V1AppRootOverlay>));
      await render();
      await expect.poll(() => host.textContent).toContain("Cleanup starts when you confirm.");
      await userEvent.click(button()!);
      await expect.poll(() => button()?.textContent?.trim()).toBe("Cleaning up…");
      expect(host.textContent).toContain("Cleaning up now. On a busy machine this can take a few minutes");
      // Past the bound: an ordinary command sent after the confirm has timed out, the confirm is still running, no
      // failure toast shows, and the button cannot start another run.
      expect(await client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "seen" })).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
      expect(document.body.textContent).not.toContain("Could not start worktree cleanup");
      expect(button()?.disabled).toBe(true);
      expect(button()?.getAttribute("aria-busy")).toBe("true");
      button()?.click();
      expect(fake.confirms).toBe(1);
      await page.screenshot({ element: host, path: output + `panel-running-${theme}.png` });
      // Leaving Settings and coming back still shows the run.
      await act(async () => root.render(<V1AppRootOverlay>{null}</V1AppRootOverlay>));
      await render();
      await expect.poll(() => button()?.textContent?.trim()).toBe("Cleaning up…");
      expect(button()?.disabled).toBe(true);
      // The host answers when the run is done: the preview goes away, still without a failure.
      await act(async () => fake.finish());
      await expect.poll(() => host.textContent).not.toContain("Worktree cleanup preview");
      expect(document.body.textContent).not.toContain("Could not start worktree cleanup");
      expect(fake.confirms).toBe(1);
    } finally {
      await act(async () => root.unmount());
      host.remove(); installCleanupPort(null); client.close();
      document.documentElement.classList.remove("dark");
      document.documentElement.style.colorScheme = "";
    }
  });
}

