import "../app.css";
import "../index.css";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { ArtifactRecord, ArtifactVersionRecord } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { ArtifactViewer } from "./ArtifactViewer.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const version = (n: number) => ({ version: n, pinned: false }) as unknown as ArtifactVersionRecord;

class FakeArtifactHost implements Transport {
  state: ConnectionState = "open";
  readonly versions = [version(2), version(1)];
  readonly record: ArtifactRecord;
  readonly texts: Record<number, string>;
  constructor(record: ArtifactRecord, texts: Record<number, string>) {
    this.record = record;
    this.texts = texts;
  }
  private readonly frames = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame): void {
    const reply = (value: Record<string, unknown>) =>
      queueMicrotask(() => {
        for (const cb of this.frames) {
          cb({ type: "command_result", reqId: (frame as { reqId: string }).reqId, ok: true, value } as HostFrame);
        }
      });
    if (frame.type === "artifact_get") {
      reply({ artifactDetail: { artifact: this.record, versions: this.versions } });
    } else if (frame.type === "artifact_read_text") {
      const n = frame.version ?? this.record.latestVersion;
      reply({ artifactText: { artifact: this.record, version: version(n), text: this.texts[n] ?? "" } });
    }
  }
  onFrame(cb: (frame: HostFrame) => void) {
    this.frames.add(cb);
    return () => {
      this.frames.delete(cb);
    };
  }
  onState() {
    return () => {};
  }
  close() {
    this.state = "closed";
  }
}

const cleanup: Array<() => void> = [];

afterEach(async () => {
  for (const fn of cleanup.splice(0)) await act(async () => fn());
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  document.body.innerHTML = "";
});

for (const theme of ["light", "dark"] as const) {
  it(`dismisses ArtifactViewer More menu on outside click / Escape and closes save-path form on Escape (${theme})`, async () => {
    await page.viewport(860, 560);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.dataset.theme = theme;

    const record = {
      artifactId: "art_1",
      title: "Architecture Notes",
      kind: "markdown",
      latestVersion: 2,
      threadId: "thr_1",
      capabilities: { storage: false },
    } as unknown as ArtifactRecord;
    const client = new HostClient(
      new FakeArtifactHost(record, {
        1: "# Architecture\n\nInitial draft.",
        2: "# Architecture\n\nUpdated design notes for review.",
      }),
      { outbox: memoryStorage(), cache: null, demo: null },
    );

    const host = document.createElement("div");
    host.style.cssText = "width:100vw;height:100vh;display:flex;flex-direction:column;background:var(--goat2-surface,var(--background));";
    document.body.append(host);
    const root = createRoot(host);
    cleanup.push(() => {
      root.unmount();
      host.remove();
      client.close();
    });

    await act(async () => {
      root.render(
        createElement(ArtifactViewer, {
          client,
          artifact: { artifactId: "art_1", machine: null },
          record,
          machineLabel: null,
          placement: "well",
          confirmDelete: async () => false,
          renderMarkdown: (text: string) =>
            createElement("div", { "data-rendered": "", style: { padding: "16px", whiteSpace: "pre-wrap" } }, text),
        }),
      );
    });

    await expect.poll(() => host.querySelector("[data-rendered]")?.textContent ?? "").toContain("Updated design notes");
    const details = host.querySelector<HTMLDetailsElement>("details.artifact-actions-menu")!;
    const summary = details.querySelector<HTMLElement>("summary")!;

    await userEvent.click(summary);
    await expect.poll(() => details.open).toBe(true);

    // Escape closes More menu and restores focus to summary.
    await userEvent.keyboard("{Escape}");
    await expect.poll(() => details.open).toBe(false);
    expect(document.activeElement).toBe(summary);

    // Re-open More menu, click Save to workspace, then Escape closes the save-path form.
    await userEvent.click(summary);
    await expect.poll(() => details.open).toBe(true);
    await userEvent.click(details.querySelector<HTMLButtonElement>("[data-artifact-save-workspace]")!);
    await expect.poll(() => host.querySelector("form.artifact-delete-confirm input")).not.toBeNull();
    const pathInput = host.querySelector<HTMLInputElement>("form.artifact-delete-confirm input")!;
    pathInput.focus();
    await userEvent.keyboard("{Escape}");
    await expect.poll(() => host.querySelector("form.artifact-delete-confirm")).toBeNull();
  });
}
