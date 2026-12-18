// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { AtomRegistry } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const probes = vi.hoisted(() => ({
  getLocalVoiceTranscriber: vi.fn(() => ({ prepare: vi.fn() })),
  voiceGrantRead: vi.fn(),
  voiceEnvRead: vi.fn(),
}));

vi.mock("react-native", () => ({
  AppState: { addEventListener: vi.fn(() => ({ remove: () => {} })) },
  Platform: { OS: "ios" },
}));
vi.mock("react-native-reanimated", () => ({
  useSharedValue: (v: unknown) => ({ value: v, set: () => {} }),
}));
vi.mock("../../native/voiceTranscription", () => ({
  getLocalVoiceTranscriber: probes.getLocalVoiceTranscriber,
  getVoiceTranscriber: vi.fn(() => null),
}));
vi.mock("./voiceGrant", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    voiceGrantAtom: Atom.make(() => {
      probes.voiceGrantRead();
      return null;
    }),
  };
});
vi.mock("./voiceEnvironment", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    voiceRequestContextsAtom: Atom.make(() => {
      probes.voiceEnvRead();
      return new Map();
    }),
  };
});
vi.mock("../../state/session", () => ({
  useEnvironmentScope: () => false,
  usePreparedConnection: () => ({ _tag: "None" }),
}));
vi.mock("../../state/preferences", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    mobilePreferencesAtom: Atom.make(null),
    updateMobilePreferencesAtom: Atom.make(null),
  };
});

import { VoiceInputProvider, useGlobalVoiceInput } from "./VoiceInputProvider";

describe("VoiceInputProvider cold root mount", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    probes.getLocalVoiceTranscriber.mockClear();
    probes.voiceGrantRead.mockClear();
    probes.voiceEnvRead.mockClear();
  });

  it("does not run synchronous native voice availability probes or read voice grant on cold root mount", async () => {
    const registry = AtomRegistry.make();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    let contextValue!: ReturnType<typeof useGlobalVoiceInput>;

    function PassiveChild() {
      contextValue = useGlobalVoiceInput();
      return null;
    }

    try {
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <VoiceInputProvider>
              <PassiveChild />
            </VoiceInputProvider>
          </RegistryContext.Provider>,
        );
      });

      // Cold root mount must NOT touch native transcription probe, Keychain voice grant, or connection voice contexts.
      expect(probes.getLocalVoiceTranscriber).not.toHaveBeenCalled();
      expect(probes.voiceGrantRead).not.toHaveBeenCalled();
      expect(probes.voiceEnvRead).not.toHaveBeenCalled();
      expect(contextValue.state.phase).toBe("idle");

      // Once a composer requests voice availability, the observer activates and resolves availability.
      await act(async () => {
        contextValue.requestAvailability();
      });
      await vi.waitFor(async () => {
        await act(async () => {});
        expect(probes.getLocalVoiceTranscriber).toHaveBeenCalled();
        expect(probes.voiceGrantRead).toHaveBeenCalled();
        expect(contextValue.isAvailable).toBe(true);
      });
    } finally {
      await act(async () => root.unmount());
      container.remove();
      registry.dispose();
    }
  });
});
