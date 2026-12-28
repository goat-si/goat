// @vitest-environment jsdom
// Send with a cloud account chosen, while what the account offers or what the person wants changes under it.
import { afterEach, expect, it, vi } from "vitest";
import { setup, tick } from "../host/client.test-utils.ts";
import { FakeCloudAgents } from "../host/fakeCloudAgents.ts";
import type { CloudCheckout } from "./cloudCheck.ts";
import { changeCloudChoices, pickCloudTarget, readCloudDraft, resetCloudDraft } from "./cloudDraftStore.ts";
import { loadCloudAccounts } from "./cloudOverviews.ts";
import { forgetOpenStarts } from "./cloudStartKeys.ts";
import { startAndKeep, startCloudFromComposer } from "./startCloudAgent.ts";

const place = vi.hoisted(() => ({ checkout: null as unknown }));
vi.mock("./draftCheckout.ts", () => ({ draftCheckout: () => place.checkout }));

afterEach(() => { resetCloudDraft(); forgetOpenStarts(); window.localStorage.clear(); });

const text = { text: "Tidy the readme", attachments: 0, references: 0 };
const folder: CloudCheckout = { cwd: "/repo", machine: null, threadId: null, remoteUrl: "git@github.com:goat-si/goat.git", remoteName: "origin", branch: null, fromFolder: true };

async function chosen(checkout: CloudCheckout | null) {
  place.checkout = checkout;
  const { fake, client } = setup();
  const scene = new FakeCloudAgents();
  fake.serveCloudAgents(scene);
  await tick();
  await loadCloudAccounts(client, null);
  pickCloudTarget({ providerId: "devinCloud", providerInstanceId: "devin-work", machine: null });
  changeCloudChoices({ model: "swe-2", effort: "high" });
  const starts = () => scene.seen.flatMap((frame) => (frame.type === "cloud_agent" && frame.request.kind === "spawn" ? [frame.request.input] : []));
  const offer = (models: Array<{ id: string; efforts: string[] }>) => {
    scene.providers = scene.providers.map((provider) => (provider.capabilities ? { ...provider, capabilities: { ...provider.capabilities, models } } : provider));
  };
  return { client, scene, starts, offer };
}

it.each([
  ["model", [{ id: "swe-3", efforts: ["high"] }], { model: null, effort: null }],
  ["effort", [{ id: "swe-2", efforts: ["low"] }], { model: "swe-2", effort: null }],
] as const)("starts nothing when the chosen %s is gone, and says so once", async (_what, models, left) => {
  const { client, starts, offer } = await chosen(null);
  offer(models.map((model) => ({ id: model.id, efforts: [...model.efforts] })));
  const first = await startCloudFromComposer(client, text);
  expect(first).toMatchObject({ sent: false, message: expect.stringContaining("Devin no longer offers") });
  expect(starts()).toEqual([]);
  // The composer names what is left, so sending again is a choice.
  expect(readCloudDraft()).toMatchObject({ panelOpen: false, choices: left });
  expect(await startCloudFromComposer(client, text)).toEqual({ sent: true });
  expect(starts()).toHaveLength(1);
  expect(starts()[0]).not.toHaveProperty("effort");
  expect(starts()[0]?.model).toBe(left.model ?? undefined);
});

it("starts nothing when the choice went while the repository was checked", async () => {
  const { client, scene, starts, offer } = await chosen(folder);
  scene.hold = "git_status";
  const sending = startCloudFromComposer(client, text);
  await vi.waitFor(() => { expect(scene.seen.at(-1)?.type).toBe("git_status"); });
  offer([{ id: "swe-3", efforts: [] }]);
  // The panel reads the accounts too.
  await loadCloudAccounts(client, null);
  scene.release();
  expect(await sending).toMatchObject({ sent: false, message: expect.stringContaining("Devin no longer offers") });
  expect(starts()).toEqual([]);
  expect(await startCloudFromComposer(client, text)).toEqual({ sent: true });
  expect(starts()).toHaveLength(1);
});

it("has no way to start with a choice that is gone", async () => {
  const { client, starts, offer } = await chosen(null);
  const { target, choices } = readCloudDraft();
  offer([]);
  await loadCloudAccounts(client, null);
  if (!target) throw new Error("no account");
  expect(await startAndKeep(client, { target, prompt: "Go", repos: [], choices })).toMatchObject({ ok: false, outcome: "refused", reason: "choice_gone" });
  expect(starts()).toEqual([]);
});

it("sends the chosen model and effort", async () => {
  const { client, starts } = await chosen(folder);
  expect(await startCloudFromComposer(client, text)).toEqual({ sent: true });
  expect(starts()).toMatchObject([{ model: "swe-2", effort: "high" }]);
});

it("starts nothing when a person changes the choice while the repository is checked", async () => {
  const { client, scene, starts } = await chosen(folder);
  scene.hold = "git_status";
  const sending = startCloudFromComposer(client, text);
  await vi.waitFor(() => { expect(scene.seen.at(-1)?.type).toBe("git_status"); });
  changeCloudChoices({ model: "swe-2-fast", effort: null });
  scene.release();
  expect(await sending).toEqual({ sent: false, message: null });
  expect(starts()).toEqual([]);
  expect(readCloudDraft().choices).toMatchObject({ model: "swe-2-fast", effort: null });
});
