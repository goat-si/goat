import { describe, expect, it, vi } from "vite-plus/test";
import type { EnvironmentId } from "@goat2/contracts";
import { EMPTY_MEDIA_STUDIO_DRAFT, resolveMediaStudioModel, type MediaCapabilitiesResponse } from "@goat2/client";

vi.mock("./api", () => ({ fetchMobileMediaCapabilities: vi.fn() }));

import { fetchMobileMediaCapabilities } from "./api";
import { applyMobileMediaCapabilities, ensureMobileMediaCapabilitiesLoaded } from "./capabilitiesStore";
import { getMobileMediaStudioDraft, updateMobileMediaStudioDraft } from "./events";

function makeCaps(openaiConfigured: boolean, codexConfigured: boolean): MediaCapabilitiesResponse {
  return {
    models: [
      {
        provider: "openai",
        modelId: "gpt-image-2.6-sunburst",
        displayName: "GPT Image 2.6",
        kind: "image",
        operations: ["generate_image", "edit_image"],
        configured: openaiConfigured,
        routeKind: "byok",
        maxReferenceImages: 4,
        supportsTransparentBackground: true,
        supportsMask: true,
        supportsSvg: false,
        supportsFirstFrame: false,
        supportsLastFrame: false,
        maxKeyframes: 0,
        supportsAudio: false,
        supportsVideoEdit: false,
        supportsVideoExtend: false,
        aspectRatios: ["1:1"],
        resolutions: [],
        durationsSeconds: [],
      },
      {
        provider: "codex_cli",
        modelId: "codex-cli-image",
        displayName: "Codex CLI Image",
        kind: "image",
        operations: ["generate_image", "edit_image"],
        configured: codexConfigured,
        routeKind: "byos_cli",
        maxReferenceImages: 4,
        supportsTransparentBackground: true,
        supportsMask: false,
        supportsSvg: false,
        supportsFirstFrame: false,
        supportsLastFrame: false,
        maxKeyframes: 0,
        supportsAudio: false,
        supportsVideoEdit: false,
        supportsVideoExtend: false,
        aspectRatios: ["1:1"],
        resolutions: [],
        durationsSeconds: [],
      },
    ],
  };
}

describe("mobile media capabilities pinning", () => {
  it("pins implicit default model on key save and remote refresh so Generate never silently switches to paid BYOK", () => {
    const envId = "env_pin_test" as EnvironmentId;
    updateMobileMediaStudioDraft(envId, () => ({ ...EMPTY_MEDIA_STUDIO_DRAFT, prompt: "minimal vase" }));

    // Initial capabilities: only free Codex CLI is configured (draft.modelId is null).
    const initial = makeCaps(false, true);
    applyMobileMediaCapabilities(envId, initial);
    expect(resolveMediaStudioModel(initial, getMobileMediaStudioDraft(envId))?.provider).toBe("codex_cli");

    // Capabilities update adds higher-precedence paid OpenAI BYOK (e.g. key save or remote refresh).
    const afterByokAdded = makeCaps(true, true);
    applyMobileMediaCapabilities(envId, afterByokAdded);
    const pinnedDraft = getMobileMediaStudioDraft(envId);
    expect(pinnedDraft.provider).toBe("codex_cli");
    expect(pinnedDraft.modelId).toBe("codex-cli-image");
    expect(resolveMediaStudioModel(afterByokAdded, pinnedDraft)?.provider).toBe("codex_cli");

    // Disabling Codex CLI afterwards leaves resolution null (demands explicit choice, never jumps to paid OpenAI).
    const afterCodexDisabled = makeCaps(true, false);
    applyMobileMediaCapabilities(envId, afterCodexDisabled);
    expect(resolveMediaStudioModel(afterCodexDisabled, getMobileMediaStudioDraft(envId))).toBeNull();
  });

  it("pins implicit default model across a failed refresh (ready CLI -> error -> ready BYOK+CLI)", async () => {
    const envId = "env_refresh_error_test" as EnvironmentId;
    updateMobileMediaStudioDraft(envId, () => ({ ...EMPTY_MEDIA_STUDIO_DRAFT, prompt: "ceramic bowl" }));
    const fetchMock = vi.mocked(fetchMobileMediaCapabilities);
    const fakeTarget = {} as Parameters<typeof ensureMobileMediaCapabilitiesLoaded>[1];

    // 1. Ready with only Codex CLI (implicit default, draft.modelId === null).
    applyMobileMediaCapabilities(envId, makeCaps(false, true));
    expect(getMobileMediaStudioDraft(envId).modelId).toBeNull();

    // 2. Forced refresh fails -> error state MUST pin Codex CLI before clearing cached data.
    fetchMock.mockRejectedValueOnce(new Error("temporary network blip"));
    ensureMobileMediaCapabilitiesLoaded(envId, fakeTarget, true);
    await Promise.resolve();
    await Promise.resolve();
    expect(getMobileMediaStudioDraft(envId).provider).toBe("codex_cli");
    expect(getMobileMediaStudioDraft(envId).modelId).toBe("codex-cli-image");

    // 3. Subsequent refresh succeeds with higher-precedence paid BYOK + CLI -> stays on Codex CLI!
    const recovered = makeCaps(true, true);
    fetchMock.mockResolvedValueOnce(recovered);
    ensureMobileMediaCapabilitiesLoaded(envId, fakeTarget, true);
    await Promise.resolve();
    await Promise.resolve();
    expect(resolveMediaStudioModel(recovered, getMobileMediaStudioDraft(envId))?.provider).toBe("codex_cli");
  });
});
