import { beforeEach, expect, it, vi } from "vitest";
import type { MediaModelCapability } from "@goat2/client";

const api = vi.hoisted(() => ({ setMediaProviderEnabledViaApi: vi.fn(async () => ({})), saveMediaProviderKeyViaApi: vi.fn(async () => ({})), deleteMediaProviderKeyViaApi: vi.fn(async () => ({})) }));
const draft = vi.hoisted(() => ({ value: { provider: null as string | null, modelId: null as string | null } }));
const apply = vi.hoisted(() => vi.fn());
vi.mock("../../media-gen/api.ts", () => api);
vi.mock("../../media-gen/capabilitiesStore.ts", () => ({ applyMediaCapabilities: apply }));
vi.mock("../../media-gen/studio.ts", () => ({ setMediaStudioDraft: (next: (d: typeof draft.value) => typeof draft.value) => { draft.value = next(draft.value); } }));
import { deleteMediaProviderKey, saveMediaProviderKey, toggleMediaProvider } from "./mediaProviderActions.ts";

const model = { provider: "openai", modelId: "img-1" } as MediaModelCapability;
beforeEach(() => { draft.value = { provider: null, modelId: null }; apply.mockClear(); });

it("keeps the route a person loses, so no other one is picked for them", async () => {
  await toggleMediaProvider("openai", false, model);
  expect(draft.value).toEqual({ provider: "openai", modelId: "img-1" });
  draft.value = { provider: null, modelId: null };
  await deleteMediaProviderKey("openai", model);
  expect(draft.value).toEqual({ provider: "openai", modelId: "img-1" });
  expect(apply).toHaveBeenCalledTimes(2);
});

it("leaves the draft alone for another provider, for one switched on, for a new key, and for a chosen model", async () => {
  await toggleMediaProvider("google", false, model);
  await toggleMediaProvider("openai", true, model);
  await saveMediaProviderKey("openai", "key");
  await deleteMediaProviderKey("google", null);
  expect(draft.value).toEqual({ provider: null, modelId: null });
  draft.value = { provider: "google", modelId: "chosen" };
  await toggleMediaProvider("openai", false, model);
  expect(draft.value).toEqual({ provider: "google", modelId: "chosen" });
});
