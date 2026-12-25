// @vitest-environment jsdom
// The "Import from Codex" dialog against the demo host (#7315).
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { openCodexImport } from "./CodexImportDialog.tsx";
import type { ImportClient } from "./codexImport.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let host: HostClient;
beforeEach(async () => {
  setWebLocaleForTest("en");
  host = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "test" });
  await vi.waitFor(() => expect(host.getSnapshot().connection).toBe("open"));
});
afterEach(async () => {
  const close = document.querySelector<HTMLElement>('[data-codex-import] [aria-label="Close"]');
  if (close) await act(async () => close.click());
  host.close();
  setWebLocaleForTest(null);
});

const $ = (selector: string) => document.querySelector<HTMLElement>("[data-codex-import] " + selector);
const phase = () => document.querySelector("[data-codex-import]")?.getAttribute("data-codex-import");
const until = (check: () => void) => vi.waitFor(async () => { await act(async () => {}); check(); }, { timeout: 10_000 });
const click = (selector: string) => act(async () => { $(selector)!.click(); });
const group = (key: string) => '[data-codex-import-group="' + key + '"]';
const counts = () => [...document.querySelectorAll("[data-codex-import-group]")]
  .map((g) => [g.getAttribute("data-codex-import-group"), g.querySelector("button[aria-expanded] > .tabular-nums")?.textContent]);
const run = () => $("[data-codex-import-run]") as HTMLButtonElement;

async function open(client: ImportClient = host) {
  await act(async () => openCodexImport(client, null));
  await until(() => expect(phase()).toBe("choose"));
}

describe("CodexImportDialog", () => {
  it("offers every active conversation by project and changes a whole project at once", async () => {
    await open();
    expect(counts()).toEqual([["goat", "2/2"], ["site", "2/2"], ["none", "2/2"]]);
    expect(run().textContent).toBe("Import 6");
    await click(group("goat") + ' [role="checkbox"]');
    expect(counts()[0]).toEqual(["goat", "0/2"]);
    expect(run().textContent).toBe("Import 4");
    // One conversation of it again: its project shows as partly picked.
    await click(group("goat") + " button[aria-expanded]");
    expect($(group("goat"))!.querySelectorAll("[data-codex-import-row]")).toHaveLength(2);
    await click(group("goat") + ' [data-codex-import-row] [role="checkbox"]');
    expect(counts()[0]).toEqual(["goat", "1/2"]);
    expect($(group("goat") + ' [role="checkbox"]')!.getAttribute("aria-checked")).toBe("mixed");
    expect(run().textContent).toBe("Import 5");
  });

  it("shows archived conversations only when asked, not picked", async () => {
    await open();
    await click("[data-codex-import-archived]");
    expect(counts()).toEqual([["goat", "2/3"], ["site", "2/2"], ["old", "0/1"], ["none", "2/2"]]);
    expect($(group("old"))!.textContent).toContain("Folder not found");
    expect(run().textContent).toBe("Import 6");
    await click("[data-codex-import-all]");
    expect(run().textContent).toBe("Import 8");
    await click("[data-codex-import-archived]");
    expect(run().textContent).toBe("Import 6");
  });

  it("imports, says what came over, and lists only the rest afterwards", async () => {
    await open();
    run().focus();
    await click("[data-codex-import-run]");
    await until(() => expect(phase()).toBe("done"));
    expect($("[data-codex-import-result]")!.textContent).toBe("Imported: 6New projects: 2");
    expect(document.activeElement).toBe($('[data-slot="dialog-action"]'));
    await act(async () => { [...document.querySelectorAll<HTMLElement>("[data-codex-import] button")].find((b) => b.textContent === "Read the list again")!.click(); });
    await until(() => expect(phase()).toBe("choose"));
    expect(document.querySelector("[data-codex-import]")!.textContent).toContain("Only archived conversations are left");
    expect(run().disabled).toBe(true);
  });

  it("shows how far it is while it imports, and lets the person stop once", async () => {
    let finish = () => {};
    const gate = new Promise<void>((resolve) => { finish = resolve; });
    await open({ command: async (...args: Parameters<ImportClient["command"]>) => {
      if (args[0].type === "import_codex_threads") await gate;
      return host.command(...args);
    } } as ImportClient);
    await click("[data-codex-import-run]");
    const bar = $('[role="progressbar"]')!;
    expect([bar.getAttribute("aria-valuenow"), bar.getAttribute("aria-valuemax"), bar.getAttribute("aria-valuetext")]).toEqual(["0", "6", "Imported 0 of 6"]);
    const stop = $('[data-slot="dialog-action"]')!;
    expect(stop.textContent).toBe("Stop");
    await act(async () => stop.click());
    expect(stop.getAttribute("aria-disabled")).toBe("true");
    finish();
    await until(() => expect(phase()).toBe("done"));
    expect(stop.textContent).toBe("Close");
    expect(stop.hasAttribute("aria-disabled")).toBe(false);
  });

  it("keeps the host's words when it refuses the import, and starts clean when read again", async () => {
    let refuse = true;
    await open({ command: async (...args: Parameters<ImportClient["command"]>) => (args[0].type === "import_codex_threads" && refuse
      ? { type: "command_result", reqId: "r", ok: false, error: { code: "permission_denied", reason: "not_allowed", message: "This machine does not accept imports.", retryable: false } }
      : host.command(...args)) } as ImportClient);
    await click("[data-codex-import-run]");
    await until(() => expect(phase()).toBe("failed"));
    expect($('[role="alert"]')!.textContent).toBe("This machine does not accept imports.");
    expect($("[data-codex-import-result]")!.textContent).toBe("Imported: 0");
    refuse = false;
    await act(async () => { [...document.querySelectorAll<HTMLElement>("[data-codex-import] button")].find((b) => b.textContent === "Read the list again")!.click(); });
    await until(() => expect(phase()).toBe("choose"));
    expect($('[role="alert"]')).toBeNull();
    expect(run().textContent).toBe("Import 6");
  });
});
