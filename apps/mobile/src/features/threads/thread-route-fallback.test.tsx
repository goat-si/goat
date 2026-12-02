// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const textInputProps = vi.hoisted(() => ({
  latest: null as {
    readonly value?: string;
    readonly placeholder?: string;
    readonly accessibilityLabel?: string;
    readonly onChangeText?: (text: string) => void;
  } | null,
  enqueueThreadOutboxMessage: vi.fn(async () => {}),
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { readonly children?: ReactNode; readonly testID?: string }) =>
    createElement("div", { "data-testid": props.testID }, props.children),
  Pressable: (props: {
    readonly children?: ReactNode;
    readonly testID?: string;
    readonly accessibilityLabel?: string;
    readonly disabled?: boolean;
    readonly onPress?: () => void;
  }) =>
    createElement(
      "button",
      {
        type: "button",
        "data-testid": props.testID,
        "aria-label": props.accessibilityLabel,
        disabled: props.disabled,
        onClick: props.disabled ? undefined : props.onPress,
      },
      props.children,
    ),
  TextInput: (props: {
    readonly value?: string;
    readonly placeholder?: string;
    readonly accessibilityLabel?: string;
    readonly onChangeText?: (text: string) => void;
  }) => {
    textInputProps.latest = props;
    return createElement("textarea", {
      "aria-label": props.accessibilityLabel,
      placeholder: props.placeholder,
      value: props.value,
      onChange: () => {},
    });
  },
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));

vi.mock("@react-navigation/native", () => ({
  StackActions: { replace: vi.fn() },
  useNavigation: () => ({ dispatch: vi.fn() }),
}));

vi.mock("../../lib/uuid", () => ({
  uuidv4: () => "test-uuid-1",
}));

vi.mock("expo-file-system", () => ({
  Directory: class {
    create() {}
  },
  File: class {
    exists = false;
    async text() {
      return "{}";
    }
  },
  Paths: { document: "/tmp" },
}));

vi.mock("../../components/ui/AppBar", () => ({
  AppBar: () => null,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) =>
    createElement("span", null, props.children),
}));

vi.mock("../../components/ui/EmptyState", () => ({
  EmptyState: () => null,
}));

vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: (props: { readonly children?: ReactNode }) =>
    createElement("div", null, props.children),
}));

vi.mock("../../components/ui/ShimmerSkeleton", () => ({
  NonBlockingSyncStrip: (props: { readonly label?: string }) =>
    createElement("span", { "data-testid": "sync-strip" }, props.label),
  ThreadDetailSkeleton: () => null,
}));

vi.mock("../../state/entities", () => ({
  useProjects: () => [],
}));

vi.mock("../../state/thread-outbox", () => ({
  enqueueThreadOutboxMessage: textInputProps.enqueueThreadOutboxMessage,
}));

vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({ layout: { usesSplitView: false } }),
}));

vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeVariables: {
      "--color-header": "#000",
      "--color-placeholder": "#888",
    },
  }),
}));

vi.mock("../workspace/useAndroidWorkspaceNavigation", () => ({
  useWorkspaceBackNavigation: () => vi.fn(),
}));

vi.mock("./ThreadScreenHost", () => ({
  ThreadScreenFallback: (props: { readonly children?: ReactNode }) =>
    createElement("div", null, props.children),
}));

import { SafeGTContext } from "../../i18n/safeGT";
import { scopedThreadKey } from "../../lib/scopedEntities";
import {
  readHotShellSnapshotSync,
  resetHotShellStoreForTests,
  updateHotShellComposerDraftSync,
} from "../../persistence/hot-shell-store";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  clearComposerDraft,
  composerDraftsAtom,
  getComposerDraftSnapshot,
  useComposerDraft,
} from "../../state/use-composer-drafts";
import { ThreadHydratingShell } from "./thread-route-fallback";

const ENV_ID = EnvironmentId.make("machine-1");
const THREAD_ID = ThreadId.make("thread-42");
const DRAFT_KEY = scopedThreadKey(ENV_ID, THREAD_ID);

describe("ThreadHydratingShell draft handoff and localization", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    textInputProps.latest = null;
    textInputProps.enqueueThreadOutboxMessage.mockReset();
    textInputProps.enqueueThreadOutboxMessage.mockResolvedValue(undefined);
    resetHotShellStoreForTests();
    clearComposerDraft(DRAFT_KEY);
    appAtomRegistry.set(composerDraftsAtom, {});
  });

  afterEach(() => {
    clearComposerDraft(DRAFT_KEY);
  });

  it("persists typed text into the shared composer draft store and hot-shell so it survives handoff to ThreadDetailScreen", async () => {
    const container = document.createElement("div");
    const root = createRoot(container);

    let handedOffText = "";
    function MountedThreadDetailConsumer() {
      const draft = useComposerDraft(DRAFT_KEY);
      handedOffText = draft.text;
      return createElement("div", null, draft.text);
    }

    try {
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={appAtomRegistry}>
            <ThreadHydratingShell title="Fix CI" environmentId={ENV_ID} threadId={THREAD_ID} />
          </RegistryContext.Provider>,
        );
      });

      expect(textInputProps.latest).not.toBeNull();
      expect(textInputProps.latest?.value).toBe("");

      // Simulate typing while the thread is still hydrating.
      await act(async () => {
        textInputProps.latest?.onChangeText?.("Check the flaky migration test");
      });

      expect(textInputProps.latest?.value).toBe("Check the flaky migration test");
      expect(getComposerDraftSnapshot(DRAFT_KEY).text).toBe("Check the flaky migration test");
      expect(readHotShellSnapshotSync()?.composerDrafts[DRAFT_KEY]).toBe(
        "Check the flaky migration test",
      );

      // Unmount ThreadHydratingShell and mount the real ThreadDetailScreen draft consumer.
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={appAtomRegistry}>
            <MountedThreadDetailConsumer />
          </RegistryContext.Provider>,
        );
      });

      expect(handedOffText).toBe("Check the flaky migration test");
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });

  it("hydrates an existing hot-shell draft and translates fallback labels through SafeGTContext", async () => {
    updateHotShellComposerDraftSync(DRAFT_KEY, "Draft from L1 hot shell");
    const container = document.createElement("div");
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={appAtomRegistry}>
            <SafeGTContext.Provider value={(source) => `[i18n:${source}]`}>
              <ThreadHydratingShell environmentId={ENV_ID} threadId={THREAD_ID} />
            </SafeGTContext.Provider>
          </RegistryContext.Provider>,
        );
      });

      expect(textInputProps.latest?.value).toBe("Draft from L1 hot shell");
      expect(textInputProps.latest?.placeholder).toBe("[i18n:Message…]");
      expect(container.textContent).toContain("[i18n:Thread]");
      expect(container.textContent).toContain("[i18n:Syncing…]");
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });

  it("queues a typed message directly to the thread outbox while hydrating and clears the draft", async () => {
    const container = document.createElement("div");
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={appAtomRegistry}>
            <ThreadHydratingShell title="Fix CI" environmentId={ENV_ID} threadId={THREAD_ID} />
          </RegistryContext.Provider>,
        );
      });

      const sendButton = container.querySelector(
        '[data-testid="hydrating-composer-send"]',
      ) as HTMLButtonElement | null;
      expect(sendButton).not.toBeNull();
      expect(sendButton?.disabled).toBe(true);

      await act(async () => {
        textInputProps.latest?.onChangeText?.("Run the unit tests now");
      });
      expect(sendButton?.disabled).toBe(false);

      await act(async () => {
        sendButton?.click();
      });

      expect(textInputProps.enqueueThreadOutboxMessage).toHaveBeenCalledOnce();
      expect(textInputProps.enqueueThreadOutboxMessage).toHaveBeenCalledWith(
        expect.objectContaining({
          environmentId: ENV_ID,
          threadId: THREAD_ID,
          text: "Run the unit tests now",
          attachments: [],
          dispatchMode: "queue",
        }),
      );
      // Draft cleared cleanly from both composer draft store and L1 hot-shell snapshot
      expect(textInputProps.latest?.value).toBe("");
      expect(getComposerDraftSnapshot(DRAFT_KEY).text).toBe("");
      expect(readHotShellSnapshotSync()?.composerDrafts[DRAFT_KEY]).toBeUndefined();
      // Queued confirmation strip shown
      expect(
        container.querySelector('[data-testid="hydrating-composer-queued-notice"]')?.textContent,
      ).toContain("Message queued — sends once synced");
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });
});
