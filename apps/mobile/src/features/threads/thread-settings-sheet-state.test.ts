import { afterEach, beforeEach, describe, expect, it } from "@effect/vitest";
import { vi } from "vite-plus/test";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";

import { EnvironmentId, ProviderInstanceId, type ProviderOptionSelection } from "@goat2/contracts";
import { clearRemoteSideChatForkCapability, setRemoteSideChatForkCapability } from "@goat2/client/remote-capabilities";

import type { ModelOption } from "../../lib/modelOptions";
import { appAtomRegistry } from "../../state/atom-registry";
import { modelOptionMemoryAtom } from "../../state/use-composer-drafts";
import {
  canSelectModel,
  popoverSheetHeight,
  visibleCatalogModels,
} from "./thread-settings-sheet-state";
import { ThreadComposer } from "./ThreadComposer";
import type { ThreadComposerProps } from "./thread-composer-props";

vi.hoisted(() =>
  Object.assign(globalThis, {
    __DEV__: true,
    expo: {
      EventEmitter: class {
        readonly native = true;
      },
    },
  }),
);

const planSwitch = vi.hoisted(() => ({ on: false }));
vi.mock("@goat2/client/plan-mode-switch", () => ({
  get GOAT2_PLAN_MODE_ENABLED() {
    return planSwitch.on;
  },
}));

const route = vi.hoisted(() => ({
  session: null as { readonly ownerId: string; readonly onUpdateInteractionMode?: unknown } | null,
  menuMode: undefined as unknown,
  offersSideChat: undefined as boolean | undefined,
  focus: () => {},
  screens: [] as string[],
}));

vi.mock("@react-navigation/native", async () => {
  const { useEffect } = await import("react");
  return {
    StackActions: { push: (name: string) => name },
    useNavigation: () => ({
      dispatch: (name: string) => route.screens.push(name),
      addListener: () => () => {},
    }),
    useFocusEffect: (callback: () => void) => {
      useEffect(() => {
        route.focus = callback;
        return () => {
          route.focus = () => {};
        };
      }, [callback]);
    },
  };
});
vi.mock("./ThreadSettingsSheet", () => ({
  useExistingThreadSettingsRoutePresentation: () => ({
    present: (session: { readonly ownerId: string }) => {
      route.session = session;
    },
    clear: (ownerId: string) => {
      if (route.session?.ownerId === ownerId) route.session = null;
    },
  }),
}));
vi.mock("./use-thread-settings-sheet-presentation", async () => {
  const { useState } = await import("react");
  return {
    useThreadSettingsSheetPresentation: () => {
      const [visible, setVisible] = useState(false);
      return {
        isActive: visible,
        isVisible: visible,
        keepsComposerExpanded: visible,
        open: () => setVisible(true),
        onDismissed: () => setVisible(false),
        onStackTransitionsFinished: () => {},
      };
    },
  };
});
vi.mock("../../components/ProviderIcon", () => ({ ProviderIcon: () => null, ProviderInstanceIcon: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  const View = ({ children }: { children?: ReactNode }) => createElement("div", null, children);
  return {
    View,
    Platform: { OS: "android" },
    Keyboard: { dismiss: () => {} },
    I18nManager: { isRTL: false },
    useWindowDimensions: () => ({ width: 390, height: 844, scale: 3, fontScale: 1 }),
  };
});
vi.mock("expo", () => ({ requireNativeModule: vi.fn(), requireOptionalNativeModule: vi.fn() }));
vi.mock("../media-gen/MobileMediaGenSheet", () => ({ MobileMediaGenSheetHost: () => null }));
vi.mock("expo-crypto", () => ({
  EncryptionKey: class {
    readonly native = true;
  },
  getRandomBytes: (length: number) => new Uint8Array(length),
  digest: async () => new Uint8Array(32),
  CryptoDigestAlgorithm: { SHA1: "SHA-1", SHA256: "SHA-256", SHA384: "SHA-384", SHA512: "SHA-512" },
}));
vi.mock("expo-secure-store", () => ({ AFTER_FIRST_UNLOCK: "afterFirstUnlock" }));
vi.mock("expo-constants", () => ({ default: {} }));
vi.mock("expo-modules-core", () => ({
  EventEmitter: class {
    readonly native = true;
  },
}));
vi.mock("react-native-reanimated", async () => {
  const { useRef } = await import("react");
  const { View } = await import("react-native");
  const animation = {
    delay: () => animation,
    duration: () => animation,
    reduceMotion: () => animation,
  };
  return {
    default: { View, createAnimatedComponent: (component: unknown) => component },
    FadeIn: animation,
    FadeOut: animation,
    ReduceMotion: { System: "system" },
    useAnimatedStyle: () => ({}),
    useSharedValue: (value: number) => useRef({ value, set: () => {} }).current,
    withTiming: (value: number) => value,
  };
});
vi.mock("@effect/atom-react", async () => {
  // The composer's Retry on a stalled run runs an atom command through the registry context.
  const { createContext } = await import("react");
  return { useAtomValue: () => ({}), useAtomRefresh: () => () => {}, RegistryContext: createContext(null) };
});
vi.mock("../../state/queued-run-edit", () => ({ setActiveComposerDraftText: () => {} }));
vi.mock("../../state/use-composer-drafts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../state/use-composer-drafts")>()),
  useComposerDraft: () => ({ text: "", attachments: [] }),
}));
vi.mock("../../state/entities", () => ({
  useProject: () => null,
  useThreadShells: () => [],
  useQuietThreadShells: () => [],
}));
vi.mock("../../state/composer-attachment-uploads", () => ({
  composerAttachmentUploadsAtom: {},
  composerAttachmentsStillUploading: () => false,
  composerAttachmentUploadBlockReason: () => null,
}));
vi.mock("../workspace/useSystemWorkspaceTabBar", () => ({ useSidebarWorkspaceTabs: () => null }));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({ setComposerEditing: () => {} }),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: { "--color-composer-panel": "#ffffff" } }),
  useAppearanceLayoutTokens: () => ({ radiusScale: 1, shadow: true, docked: false, controlGap: 8, hideAttach: false, hideVoice: false }),
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useComposerTextRole: () => ({ fontSize: 14, lineHeight: 20 }),
}));
vi.mock("../../lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({}) }));
vi.mock("../../lib/composerImages", () => ({ composerStripAttachments: () => [] }));
vi.mock("../../lib/composerImageGallery", () => ({ composerImageGallery: () => [] }));
vi.mock("../../lib/filePreviewGallery", () => ({ filePreviewGallery: () => [] }));
vi.mock("../agent-awareness/remoteRegistration", () => ({
  armAgentAwarenessLiveActivityForLocalWork: () => {},
}));
vi.mock("./use-composer-command-menu", () => ({
  useComposerCommandMenu: (options: { onUpdateInteractionMode?: unknown; offersSideChat?: boolean }) => {
    route.menuMode = options.onUpdateInteractionMode;
    route.offersSideChat = options.offersSideChat;
    return { trigger: null, items: [], skills: [], selection: null };
  },
}));
vi.mock("./useForkThread", () => ({
  useComposerFork: () => ({ offersFork: false, startFork: () => {} }),
}));
vi.mock("../voice-input/useVoiceInputController", () => ({
  useVoiceInputController: () => ({ state: { phase: "idle" }, elapsedSeconds: 0 }),
}));
vi.mock("../voice-input/ComposerDictationControl", async () => {
  const { View } = await import("react-native");
  return {
    ComposerDictationDraftContent: View,
    ComposerDictationToolbar: () => null,
    ComposerDictationCancelAction: () => null,
    ComposerDictationPrimaryAction: () => null,
    ComposerDictationStartAction: () => null,
    ComposerDictationStatus: () => null,
  };
});
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../components/ui/Dialog", () => ({ alert: () => {} }));
vi.mock("../../components/ui/AppText", () => ({ AppText: ({ children }: { children: ReactNode }) => createElement("span", null, children) }));
vi.mock("../../components/ui/GlassSurface", () => ({ GlassSurface: () => null }));
vi.mock("../../components/ui/Menu", () => ({ Menu: () => null }));
vi.mock("../../components/ComposerEditor", () => ({ ComposerEditor: () => null }));
vi.mock("../../components/ComposerToolbar", () => ({
  ComposerActionButton: (props: { accessibilityLabel: string }) =>
    createElement("button", { "aria-label": props.accessibilityLabel }),
  ComposerInlineControl: (props: { accessibilityLabel: string; onPress: () => void; suffix?: ReactNode }) =>
    createElement("button", { "aria-label": props.accessibilityLabel, onClick: props.onPress }, props.suffix),
  ComposerToolbarRow: () => null,
}));
vi.mock("../../components/FilePreviewModal", () => ({ FilePreviewModal: () => null }));
vi.mock("../../components/VideoPreviewModal", () => ({ VideoPreviewModal: () => null }));
vi.mock("../../components/ComposerAttachmentStrip", () => ({
  ComposerAttachmentStrip: () => null,
  ComposerAttachmentThumbnail: () => null,
}));
vi.mock("./ComposerAttachmentButton", () => ({ ComposerAttachmentButton: () => null }));
vi.mock("./ComposerQueuedEdit", () => ({ ComposerQueuedEditAttachments: () => null }));
vi.mock("./ComposerCommandPopover", () => ({ ComposerCommandPopover: () => null }));
// The chip renders AppSymbol, whose @tabler/icons-react-native -> react-native-svg chain loads the
// real Flow-typed react-native outside vi.mock; ThreadPromptSuggestionChip.test.tsx covers the chip.
vi.mock("./ThreadPromptSuggestionChip", () => ({ ThreadPromptSuggestionChip: () => null }));
vi.mock("./ComposerPopoverAnchor", () => ({ ComposerPopoverAnchor: () => null }));
vi.mock("./ComposerStatusSheet", () => ({
  ComposerStatusSheet: () => null,
  buildMobileComposerStatusSnapshot: () => ({
    providerModel: "",
    machine: "",
    workspace: "",
    contextUsage: "",
  }),
  openMobileComposerStatusSheet: () => {},
}));

function modelOption(
  model: string,
  options: ReadonlyArray<ProviderOptionSelection> = [],
): ModelOption {
  return {
    key: `codex:${model}`,
    label: model,
    subtitle: "",
    providerKey: "codex",
    providerLabel: "Codex",
    providerDriver: "codex",
    isDefault: false,
    isLegacy: false,
    capabilities: {
      optionDescriptors: [
        {
          id: "effort",
          label: "Reasoning",
          type: "select",
          options: [
            { id: "medium", label: "Medium", isDefault: true },
            { id: "high", label: "High" },
          ],
          currentValue: "medium",
        },
        {
          id: "serviceTier",
          label: "Service Tier",
          type: "select",
          options: [
            { id: "default", label: "Standard", isDefault: true },
            { id: "priority", label: "Fast" },
          ],
          currentValue: "default",
        },
      ],
    },
    selection: {
      instanceId: ProviderInstanceId.make("codex"),
      model,
      options,
    },
  };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
  appAtomRegistry.set(modelOptionMemoryAtom, {});
});

describe("thread settings sheet state", () => {
  it("clears the composer's settings session on return and can present it again", async () => {
    planSwitch.on = true;
    route.session = null;
    route.screens = [];
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const environmentId = EnvironmentId.make("settings-environment");
    const selection = modelOption("gpt-next", [{ id: "persistenceMode", value: false }]).selection;
    const capabilities = { optionDescriptors: [
      ...(modelOption("gpt-next").capabilities?.optionDescriptors ?? []),
      { type: "boolean", id: "persistenceMode", label: "Persistence mode", currentValue: false },
    ] };
    const persistence = { enabled: false, disabled: false, toggle: vi.fn() };
    const noop = () => {};
    const props: ThreadComposerProps = {
      environmentId,
      selectedThread: {
        id: "settings-thread",
        projectId: "settings-project",
        environmentId,
        title: "Settings regression",
        modelSelection: selection,
        runtimeMode: "full-access",
      } as ThreadComposerProps["selectedThread"],
      persistence,
      placeholder: "Message",
      environmentLabel: null,
      projectCwd: null,
      serverConfig: {
        providers: [{ instanceId: "codex", driver: "codex", showInteractionModeToggle: true, models: [{ slug: "gpt-next", name: "Test model", capabilities }] }],
        environment: { capabilities: { pullRequests: false } },
      } as unknown as ThreadComposerProps["serverConfig"],
      connectionState: "offline",
      canOperateThread: true,
      canSwitchProvider: true,
      hasCompactableConversation: false,
      queueCount: 0,
      activeThreadBusy: false,
      canStopThread: false,
      canSteerActiveTurn: false,
      followUpBehavior: "queue",
      hidden: false,
      onChangeDraftMessage: noop,
      onPickDraftMedia: async () => {},
      onPickDraftFiles: async () => {},
      onCaptureDraftPhoto: async () => {},
      onNativePasteImages: async () => {},
      onNativePasteText: async () => {},
      onRemoveDraftImage: noop,
      onStopThread: noop,
      onResumeQueue: null,
      onSendMessage: async () => null,
      onShowUsageLimits: noop,
      onUpdateModelSelection: noop,
      onUpdateRuntimeMode: noop,
      onUpdateInteractionMode: noop,
    };
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(createElement(ThreadComposer, props)));
      expect(container.querySelector('[aria-label="Start live voice"]')).not.toBeNull();
      const button = container.querySelector<HTMLButtonElement>('button[aria-label^="Model and reasoning settings"]');
      if (!button) throw new Error("Model settings control was not rendered");
      expect(button.textContent).toContain("Medium");
      expect(button.textContent).not.toContain("Persistence");
      expect(button.getAttribute("aria-label")).not.toContain("Persistence");
      await act(async () => button.click());
      expect(route.screens).toEqual(["ThreadSettingsSheet"]);
      expect(route.session).toMatchObject({ ownerId: "settings-environment:settings-thread", persistence });
      expect((route.session as { onUpdateInteractionMode?: unknown } | null)?.onUpdateInteractionMode).toBe(noop);
      expect(route.menuMode).toBe(noop);
      await act(async () => route.focus());
      expect(route.session).toBeNull();
      await act(async () => button.click());
      expect(route.screens).toEqual(["ThreadSettingsSheet", "ThreadSettingsSheet"]);
      expect(route.session).toMatchObject({ ownerId: "settings-environment:settings-thread" });
      await act(async () => root.render(createElement(ThreadComposer, {
        ...props,
        selectedThread: {
          ...props.selectedThread,
          id: "goat2-remote:peer:settings-thread" as ThreadComposerProps["selectedThread"]["id"],
          source: { ...props.selectedThread.source, remoteMachine: { nodeId: "peer", name: "Studio Mac" } },
        },
      })));
      expect.soft((route.session as { onUpdateInteractionMode?: unknown } | null)?.onUpdateInteractionMode).toBeUndefined();
      expect.soft(route.menuMode).toBeUndefined();
      expect(route.offersSideChat).toBe(false);

      const capOwner = {};
      try {
        await act(async () => {
          setRemoteSideChatForkCapability("settings-environment", capOwner, true);
        });
        expect(route.offersSideChat).toBe(true);

        // Unscoped remote thread id must still withhold /side even with capability enabled.
        await act(async () => root.render(createElement(ThreadComposer, {
          ...props,
          selectedThread: {
            ...props.selectedThread,
            source: { ...props.selectedThread.source, remoteMachine: { nodeId: "peer", name: "Studio Mac" } },
          },
        })));
        expect(route.offersSideChat).toBe(false);
      } finally {
        clearRemoteSideChatForkCapability("settings-environment", capOwner);
      }
      // Plan mode off (owner 2026-12-05): the composer offers no /plan or /default, even for a provider with Plan.
      planSwitch.on = false;
      await act(async () => root.render(createElement(ThreadComposer, props)));
      expect(route.menuMode).toBeUndefined();
    } finally {
      planSwitch.on = false;
      await act(async () => root.unmount());
      route.session = null;
    }
  });

  // regression: #16816 sync model favorites and visibility across clients
  it("cannot select a hidden model exposed only for visibility management", () => {
    const pending = modelOption("gpt-next");
    expect(
      canSelectModel(pending, [
        { providerKey: "codex", providerLabel: "Codex", models: [{ ...pending, isHidden: true }] },
      ]),
    ).toBe(false);
  });

  it("cannot select a model after sign-out removes it from the catalog", () => {
    const pending = modelOption("gemini-native");
    const group = { providerKey: "codex", providerLabel: "Codex", models: [pending] };

    expect(canSelectModel(pending, [group])).toBe(true);
    expect(canSelectModel(pending, [])).toBe(false);
    expect(
      canSelectModel(pending, [
        {
          ...group,
          models: [{ ...pending, isUnavailable: true }],
        },
      ]),
    ).toBe(false);
  });
});

describe("popoverSheetHeight", () => {
  it("hugs short content so the popover has no empty space", () => {
    expect(popoverSheetHeight({ contentHeight: 231.4, windowHeight: 844, isPad: false })).toBe(231);
  });

  it("stops below the phone sheet's maximum so the last option row can scroll into view", () => {
    expect(popoverSheetHeight({ contentHeight: 2000, windowHeight: 844, isPad: false })).toBe(675);
  });

  it("stays inside an iPad form sheet, which UIKit sizes on its own", () => {
    expect(popoverSheetHeight({ contentHeight: 2000, windowHeight: 1194, isPad: true })).toBe(560);
    expect(popoverSheetHeight({ contentHeight: 300, windowHeight: 1194, isPad: true })).toBe(300);
  });
});

it("finds legacy models by search without enabling Show legacy models", () => {
  const current = modelOption("gpt-next");
  const legacy = { ...modelOption("claude-opus-4-8"), label: "Claude Opus 4.8", isLegacy: true };
  const visible = (query: string) =>
    visibleCatalogModels({
      models: [current, legacy],
      providerLabel: "Codex",
      query,
      favoriteKeys: new Set(),
      favoritesOnly: false,
      showLegacy: false,
      isDisplayed: () => false,
    }).map((model) => model.label);
  expect(visible("")).toEqual(["gpt-next"]);
  expect(visible("   ")).toEqual(["gpt-next"]);
  expect(visible("Claude Opus 4.8")).toEqual(["Claude Opus 4.8"]);
});
