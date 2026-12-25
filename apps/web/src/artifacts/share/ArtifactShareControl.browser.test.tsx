// Sharing one version by link against the demo host's shares, in a real Chromium.
import "../../app.css";
import "../../index.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { ArtifactRecord, ArtifactShareAction } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { FakeArtifactShares } from "../../host/fakeArtifactShares.ts";
import { V1I18n } from "../../i18n.tsx";
import { ArtifactShareControl } from "./ArtifactShareControl.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanup: Array<() => void> = [];
afterEach(async () => { for (const fn of cleanup.splice(0)) await act(async () => fn()); vi.restoreAllMocks(); });

const find = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector);
const click = (selector: string) => act(async () => { find(selector)!.click(); });
const shown = (selector: string) => vi.waitFor(async () => { await act(async () => {}); expect(find(selector)).not.toBeNull(); });

async function mount(texts: Record<number, string>) {
  const host = { record: { artifactId: "a", title: "Report" } as unknown as ArtifactRecord, shares: new FakeArtifactShares(), sent: [] as ArtifactShareAction[], texts };
  const client = {
    command: async (body: { type: string; version?: number; action: ArtifactShareAction }) => {
      if (body.type === "artifact_read_text") return { ok: true, value: { artifactText: { artifact: host.record, version: { version: body.version }, text: host.texts[body.version!] } } };
      host.sent.push(body.action);
      const answer = host.shares.answer(host.record, body.action, (version) => host.texts[version] ?? null, Date.now());
      return answer.ok ? answer : { ok: false, error: answer };
    },
  } as unknown as HostClient;
  const copied = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
  const element = document.body.appendChild(document.createElement("div"));
  const root = createRoot(element);
  cleanup.push(() => { root.unmount(); element.remove(); });
  const artifact = { artifactId: "a", machine: null };
  await act(async () => root.render(<V1I18n><ArtifactShareControl client={client} artifact={artifact} title="Report" version={2} /></V1I18n>));
  const show = (version: number) => act(async () => root.render(<V1I18n><ArtifactShareControl client={client} artifact={artifact} title="Report" version={version} /></V1I18n>));
  return { host, copied, show };
}

it("shows what is taken out, creates a link, says that it is shared, copies it again and ends it", async () => {
  const { host, copied } = await mount({ 1: "old", 2: "# Report\nSee /Users/someone/notes.md\nDone" });
  expect(find("[data-artifact-share]")!.dataset.artifactShare).toBe("0");
  await click("[data-artifact-share]");
  await shown('[data-artifact-share-review="1"]');
  const changes = find(".artifact-share-changes")!.textContent!;
  expect(changes).toContain("/Users/someone/notes.md");
  expect(changes).toContain("~/notes.md");
  expect(changes).not.toContain("Done");
  await click('[data-artifact-share-life="1"]');
  await click("[data-artifact-share-create]");
  await shown("[data-artifact-share-link]");
  expect(host.sent.at(-1)).toMatchObject({ op: "create", version: 2, ttlMs: 86_400_000 });
  expect(copied).toHaveBeenCalledWith(expect.stringMatching(/#g2s2\./));
  expect(find("[data-artifact-share]")!.dataset.artifactShare).toBe("1");
  await click("[data-artifact-share-copy]");
  expect(copied).toHaveBeenCalledTimes(2);
  await click("[data-artifact-share-end]");
  await vi.waitFor(() => expect(find("[data-artifact-share-link]")).toBeNull());
  expect(find("[data-artifact-share]")!.dataset.artifactShare).toBe("0");
});

it("names and shares the reviewed version when a newer one arrives meanwhile", async () => {
  const { host, show } = await mount({ 2: "two", 3: "three" });
  await click("[data-artifact-share]");
  await shown('[data-artifact-share-review="0"]');
  await show(3);
  expect(find("[data-artifact-share-dialog]")!.textContent).toContain("can read version 2");
  await click("[data-artifact-share-create]");
  await shown("[data-artifact-share-link]");
  expect(host.sent.at(-1)).toMatchObject({ op: "create", version: 2 });
});

it("shows the new review instead of a link when the artifact changed meanwhile", async () => {
  const { host } = await mount({ 2: "clean" });
  await click("[data-artifact-share]");
  await shown('[data-artifact-share-review="0"]');
  host.texts[2] = "now /home/me/secret.txt";
  await click("[data-artifact-share-create]");
  await shown('[data-artifact-share-review="1"]');
  expect(find("[data-artifact-share-problem]")).not.toBeNull();
  expect(find("[data-artifact-share-link]")).toBeNull();
});
