import { describe, expect, it, vi } from "vite-plus/test";
vi.mock("../../state/environments", () => ({ useEnvironments: () => ({ environments: [] }) }));
vi.mock("../settings/SettingsRouteScreen.logic", () => ({ isGoat2PenTarget: () => false }));
vi.mock("./api", () => ({}));
vi.mock("./capabilitiesStore", () => ({ useMobileMediaCapabilities: vi.fn() }));
import { EMPTY_MEDIA_STUDIO_DRAFT, type MediaStudioStore } from "@goat2/client";
import { generateMobileStudioDraft } from "./useMobileMediaStudio";
const generate = vi.fn();
const store = { generate } as unknown as MediaStudioStore;
describe("studio generation", () => {
  it("returns the validation issue code", () => {
    expect(generateMobileStudioDraft(EMPTY_MEDIA_STUDIO_DRAFT, { status: "ready", data: null, error: null }, store)).toEqual({ ok: false, code: "no_model" });
  });
  it("passes the validated count to the store", () => {
    const model = { modelId: "model", provider: "test", configured: true, operations: ["generate_image"], aspectRatios: ["1:1"], resolutions: [], durationsSeconds: [], supportsReferenceImages: false, supportsMask: false, supportsFirstFrame: false, supportsAudio: false };
    const caps = { status: "ready", data: { models: [model] }, error: null } as unknown as Parameters<typeof generateMobileStudioDraft>[1];
    expect(generateMobileStudioDraft({ ...EMPTY_MEDIA_STUDIO_DRAFT, prompt: "scene", count: 3 }, caps, store)).toEqual({ ok: true });
    expect(generate).toHaveBeenCalledWith(expect.objectContaining({ operation: "generate_image" }), 3);
  });
});
