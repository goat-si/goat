// @vitest-environment jsdom
// Settings › Machines › On this machine › "Labs: Rust Pen" (Phase 4a-1): the switch follows HostSettings.penImpl and
// saves it, and its status says what the host runs (host_status.penImpl): a change waits for the next start, and
// GOAT_PEN_IMPL in the host's environment wins over the switch. Absent on a host that does not report it.
import { act } from "react";
import { createRoot } from "react-dom/client";
import type { HostSettings, PenImplChoice, PenImplStatus } from "@goat2/contracts-rs";
import { afterEach, describe, expect, it } from "vitest";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { setGoat2Navigator } from "~/npm-shims/tanstack-react-router.tsx";
import { OnThisMachineSection } from "./MachineControls.tsx";
import { PenImplLabsRow, penImplNoteKey, penImplSource, type PenImplLabsSource } from "./PenImplLabsRow.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-19T10:00:00.000Z";
let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

/** A host as the row sees it: the feeds are pushed by the test, and saves are recorded and answered by it. */
class FakeSource implements PenImplLabsSource {
  private current: { status: PenImplStatus | null; setting: PenImplChoice | null } = { status: null, setting: null };
  private readonly listeners = new Set<() => void>();
  readonly saves: PenImplChoice[] = [];
  answer: { ok: boolean; message?: string } = { ok: true };
  readonly subscribe = (cb: () => void) => {
    this.listeners.add(cb);
    return () => {
      this.listeners.delete(cb);
    };
  };
  readonly status = () => this.current.status;
  readonly setting = () => this.current.setting;
  readonly save = async (choice: PenImplChoice) => {
    this.saves.push(choice);
    return this.answer;
  };
  push(next: Partial<{ status: PenImplStatus | null; setting: PenImplChoice | null }>) {
    this.current = { ...this.current, ...next };
    act(() => {
      for (const cb of this.listeners) cb();
    });
  }
}

function mountRow(source: FakeSource) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => root.render(<PenImplLabsRow source={source} />));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

const toggle = (c: HTMLElement) => c.querySelector<HTMLButtonElement>('[data-machine-control="pen-impl"]');
const notes = (c: HTMLElement) => c.querySelector("[data-pen-impl-notes]")?.textContent ?? "";

describe("Labs: Rust Pen", () => {
  it("names only what differs from the default, Rust", () => {
    const rust: PenImplStatus = { active: "rust", source: "default" };
    expect(penImplNoteKey(rust, "rust")).toBeNull();
    expect(penImplNoteKey(rust, "go")).toBe("settings.machines.penImpl.restartGo");
    // the opt-out says Go is temporary, and switching back waits for the next start
    expect(penImplNoteKey({ active: "go", source: "setting" }, "go")).toBe("settings.machines.penImpl.runningGo");
    expect(penImplNoteKey({ active: "go", source: "setting" }, "rust")).toBe("settings.machines.penImpl.restartRust");
    // the variable wins whatever the switch says
    expect(penImplNoteKey({ active: "rust", source: "env" }, "go")).toBe("settings.machines.penImpl.envRust");
    expect(penImplNoteKey({ active: "go", source: "env" }, "rust")).toBe("settings.machines.penImpl.envGo");
  });

  it("never stays silent while Rust is blocked (no goat2-pen-rust, or no healthy Rust daemon yet)", () => {
    const missing = { active: "rust", source: "env", blocked: "binaryMissing" } as const;
    const waiting = { active: "rust", source: "default", blocked: "notRunning" } as const;
    expect(penImplNoteKey(waiting, "rust")).toBe("settings.machines.penImpl.notRunningRust");
    expect(penImplNoteKey(waiting, "go")).toBe("settings.machines.penImpl.restartGo");
    // GOAT_PEN_IMPL=rust without goat2-pen-rust: the missing executable is what matters
    expect(penImplNoteKey(missing, "go")).toBe("settings.machines.penImpl.missingRust");
    expect(penImplNoteKey({ ...waiting, source: "env" }, "rust")).toBe("settings.machines.penImpl.notRunningRust");
  });

  it("names each reason the host fell back to Go, until the person opts out", () => {
    const fallen = (fallbackReason: NonNullable<PenImplStatus["fallbackReason"]>): PenImplStatus => ({ active: "go", source: "default", fallbackReason });
    expect(penImplNoteKey(fallen("binaryMissing"), "rust")).toBe("settings.machines.penImpl.fallbackMissing");
    expect(penImplNoteKey(fallen("startFailed"), "rust")).toBe("settings.machines.penImpl.fallbackStart");
    expect(penImplNoteKey(fallen("swapFailed"), "rust")).toBe("settings.machines.penImpl.fallbackSwap");
    expect(penImplNoteKey(fallen("startFailed"), "go")).toBe("settings.machines.penImpl.runningGo");
  });

  it("is on by default, opts out to Go at the next start and back", async () => {
    const source = new FakeSource();
    const c = mountRow(source);
    expect(toggle(c)).toBeNull();
    source.push({ status: { active: "rust", source: "default" } });
    expect(toggle(c)).toBeNull();
    source.push({ setting: "rust" });
    expect(toggle(c)?.getAttribute("aria-checked")).toBe("true");
    expect(notes(c)).toBe("");
    await act(async () => {
      toggle(c)?.click();
    });
    expect(source.saves).toEqual(["go"]);
    expect(toggle(c)?.getAttribute("aria-checked")).toBe("false");
    expect(notes(c)).toBe("Restart GOAT to switch this machine back to the Go version.");
    source.push({ setting: "go" });
    expect(toggle(c)?.getAttribute("aria-checked")).toBe("false");
    // after the restart the host runs Go, which is only temporary
    source.push({ status: { active: "go", source: "setting" } });
    expect(notes(c)).toBe("This machine runs the Go version of Pen. A later update removes it.");
    await act(async () => {
      toggle(c)?.click();
    });
    expect(source.saves).toEqual(["go", "rust"]);
    expect(notes(c)).toBe("Restart GOAT to switch this machine to the Rust version.");
  });

  it("shows a fallback to Go with the host's own words and a way to diagnostics", async () => {
    const opened: (string | undefined)[] = [];
    setGoat2Navigator((options) => opened.push(options.to));
    const source = new FakeSource();
    const c = mountRow(source);
    source.push({ status: { active: "go", source: "default", fallbackReason: "startFailed", fallbackDetail: "goat2-pen-rust failed 3 times in a row" }, setting: "rust" });
    expect(toggle(c)?.getAttribute("aria-checked")).toBe("true");
    expect(notes(c)).toContain("This machine fell back to the Go version of Pen: the Rust version didn't start or stopped responding.");
    expect(c.querySelector("[data-pen-impl-detail]")?.textContent).toBe("goat2-pen-rust failed 3 times in a row");
    await act(async () => {
      c.querySelector<HTMLButtonElement>('[data-machine-control="pen-impl-diagnostics"]')?.click();
    });
    expect(opened).toEqual(["/settings/diagnostics"]);
    setGoat2Navigator(() => {});
    // back on Rust after a restart: nothing left to say
    source.push({ status: { active: "rust", source: "default" } });
    expect(c.querySelector("[data-pen-impl-notes]")).toBeNull();
  });

  it("reads settings without penImpl as the default, on", async () => {
    let onSettings: ((s: HostSettings | null) => void) | undefined;
    let onStatus: ((s: { penImpl?: PenImplStatus } | null) => void) | undefined;
    const source = penImplSource({
      watchHostStatus: (cb: typeof onStatus) => {
        onStatus = cb;
        return () => {};
      },
      watchSettings: (cb: (s: HostSettings | null) => void) => {
        onSettings = cb;
        return () => {};
      },
      updateSettings: async () => ({ ok: true }),
    } as unknown as Parameters<typeof penImplSource>[0]);
    source.subscribe(() => {});
    onSettings?.({} as HostSettings);
    expect(source.setting()).toBe("rust");
    // a host from before the default changed: absent was Go there
    onStatus?.({ penImpl: { active: "go", source: "default" } });
    expect(source.setting()).toBe("go");
    onStatus?.({ penImpl: { active: "go", source: "default", fallbackReason: "startFailed" } });
    expect(source.setting()).toBe("rust");
    onSettings?.({ penImpl: "go" } as HostSettings);
    expect(source.setting()).toBe("go");
  });

  it("says GOAT_PEN_IMPL wins over the switch", () => {
    const source = new FakeSource();
    const c = mountRow(source);
    source.push({ status: { active: "rust", source: "env" } });
    source.push({ setting: "go" });
    expect(toggle(c)?.getAttribute("aria-checked")).toBe("false");
    expect(notes(c)).toBe("GOAT_PEN_IMPL keeps this machine on the Rust version. This switch applies once it is unset.");
  });

  it("goes back to the stored choice and says why when the save fails", async () => {
    const source = new FakeSource();
    source.answer = { ok: false, message: "settings.json was written by a newer GOAT" };
    const c = mountRow(source);
    source.push({ status: { active: "rust", source: "default" } });
    source.push({ setting: "rust" });
    await act(async () => {
      toggle(c)?.click();
    });
    expect(toggle(c)?.getAttribute("aria-checked")).toBe("true");
    expect(notes(c)).toBe("Couldn't change this setting: settings.json was written by a newer GOAT");
  });

  it("is absent from On this machine on a host that does not report it", async () => {
    const client = new HostClient(new FakeHost(demoWorld(), { now: () => NOW }), { outbox: memoryStorage(), cache: null, demo: "test" });
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(NOW), desktop: true, build: null }}>
          <OnThisMachineSection />
        </HostProvider>,
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      container.remove();
    };
    for (let i = 0; i < 10; i += 1) {
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the fake host's queued frames reach React, no fake child
      });
    }
    expect(toggle(container)).toBeNull();
    expect(container.querySelector("section")).toBeNull();
  });
});
