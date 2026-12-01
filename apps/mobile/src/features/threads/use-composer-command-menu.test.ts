import { RegistryContext } from "@effect/atom-react";
import { detectComposerTrigger } from "@goat/shared/composerTrigger";
import { AtomRegistry } from "effect/reactivity";
import { act, createElement, useLayoutEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import {
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
} from "@goat/contracts";
import type { ModelOption } from "../../lib/modelOptions";
import { buildComposerModelItems } from "./composerModelMentions";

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

vi.mock("react-native", () => ({ Alert: { alert: vi.fn() } }));
vi.mock("expo", () => ({ requireNativeModule: vi.fn(), requireOptionalNativeModule: vi.fn() }));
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
vi.mock("@react-navigation/native", () => ({ useNavigation: vi.fn() }));

vi.mock("../../state/queries", () => ({
  useThreadSearch: vi.fn(),
  useComposerPathSearch: () => ({ entries: [], isPending: false }),
  useComposerPullRequestSearch: () => ({ entries: [], isPending: false, error: null }),
}));
vi.mock("../../state/use-composer-drafts", () => ({
  getComposerDraftSnapshot: vi.fn(),
  useComposerDraftSelection: vi.fn(),
  setComposerDraftContext: vi.fn(),
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "context-id" }));
vi.mock("../../state/server", async () => {
  const { AsyncResult, Atom } = await import("effect/reactivity");
  const emptyProvidersAtom = Atom.make(null);
  return {
    serverEnvironment: {
      providersValueAtom: () => emptyProvidersAtom,
      refreshProviders: {
        label: "refreshProviders",
        run: async () => AsyncResult.success({ providers: [] }),
      },
    },
    environmentServerConfigsAtom: {},
  };
});

vi.mock("../../lib/useThreadContextHosts", () => ({ useThreadContextHosts: () => new Map() }));
vi.mock("../../state/query", () => ({ useEnvironmentQuery: () => ({ data: null, error: null }) }));
vi.mock("./useComposerCapabilityContext", () => ({
  useComposerCapabilityContext: () => ({ computerUse: null }),
}));

import {
  buildComposerSlashCommandItems,
  resolveComposerCommandSelection,
  resolveComposerMenuSelection,
  resolveComposerSendIntercept,
  useComposerCommandMenu,
} from "./use-composer-command-menu";

it("keeps the built-in model picker selectable after typing the complete command", () => {
  const draftMessage = "/MODEL";
  const trigger = detectComposerTrigger(draftMessage, draftMessage.length);
  if (trigger?.kind !== "slash-command") throw new Error("Expected the slash command menu");
  const items = buildComposerSlashCommandItems({
    query: trigger.query,
    atMessageStart: true,
    hasThread: true,
    allowInteractionMode: false,
    selectedProviderStatus: null,
  });
  expect(items).toEqual([
    {
      id: "cmd:model",
      type: "slash-command",
      command: "model",
      label: "/model",
      description: "Switch model",
    },
  ]);
});

describe("resolveComposerMenuSelection", () => {
  it("prefers the caret an insertion placed in the current draft text", () => {
    expect(
      resolveComposerMenuSelection({
        draftMessage: "hello @chip ",
        ownerKey: "draft-a",
        inserted: { start: 12, end: 12 },
        local: { ownerKey: "draft-a", start: 2, end: 2 },
      }),
    ).toEqual({ start: 12, end: 12 });
  });

  it("clamps the composer's own caret when the draft shrinks", () => {
    expect(
      resolveComposerMenuSelection({
        draftMessage: "hi",
        ownerKey: "draft-a",
        inserted: null,
        local: { ownerKey: "draft-a", start: 5, end: 9 },
      }),
    ).toEqual({ start: 2, end: 2 });
  });

  it("starts at the end of the draft after switching owners", () => {
    expect(
      resolveComposerMenuSelection({
        draftMessage: "other draft",
        ownerKey: "draft-b",
        inserted: null,
        local: { ownerKey: "draft-a", start: 1, end: 1 },
      }),
    ).toEqual({ start: 11, end: 11 });
  });
});

it("lists a catalog model and inserts its reference without switching the thread", () => {
  const instanceId = ProviderInstanceId.make("codex");
  const provider = {
    instanceId,
    driver: ProviderDriverKind.make("codex"),
    enabled: true,
    installed: true,
    status: "ready",
    auth: { status: "authenticated" },
  } as ServerProvider;
  const option = {
    key: "codex:gpt-5.5",
    label: "GPT-5.5",
    subtitle: "",
    providerKey: "codex",
    providerLabel: "Codex",
    providerDriver: "codex",
    isDefault: false,
    isLegacy: false,
    capabilities: null,
    selection: { instanceId, model: "gpt-5.5" },
  } satisfies ModelOption;
  const [item] = buildComposerModelItems([option], "", [provider]);
  expect(item).toMatchObject({ type: "model", label: "GPT-5.5" });
  if (!item) throw new Error("model missing");
  expect(
    resolveComposerCommandSelection({
      draftMessage: "Compare @",
      trigger: { rangeStart: 8, rangeEnd: 9 },
      item,
      allowInteractionMode: true,
    }),
  ).toMatchObject({ text: "Compare model:codex/gpt-5.5 ", interactionMode: null });
});

describe("mobile slash commands", () => {
  const antigravity = {
    driver: ProviderDriverKind.make("antigravity"),
    showInteractionModeToggle: false,
    slashCommands: [{ name: "plan", description: "Plan with Antigravity" }],
  };

  it.each([false, true])(
    "keeps native /plan with legacy mode enabled=%s",
    (allowInteractionMode) => {
      const items = buildComposerSlashCommandItems({
        query: "pl",
        atMessageStart: true,
        hasThread: true,
        allowInteractionMode,
        selectedProviderStatus: antigravity,
      });

      expect(items).toHaveLength(1);
      expect(items[0]?.type).toBe("provider-slash-command");
      const item = items[0];
      if (!item) throw new Error("Expected the native plan command");
      expect(
        resolveComposerCommandSelection({
          draftMessage: "/pl",
          trigger: { rangeStart: 0, rangeEnd: 3 },
          item,
          allowInteractionMode,
        }),
      ).toEqual({ text: "/plan ", cursor: 6, interactionMode: null });
    },
  );

  it("still applies the GOAT plan command for supported providers", () => {
    const items = buildComposerSlashCommandItems({
      query: "plan",
      atMessageStart: true,
      hasThread: true,
      allowInteractionMode: true,
      selectedProviderStatus: {
        driver: ProviderDriverKind.make("codex"),
        slashCommands: [],
      },
    });
    const item = items[0];
    if (!item) throw new Error("Expected the T3 plan command");
    expect(
      resolveComposerCommandSelection({
        draftMessage: "/plan",
        trigger: { rangeStart: 0, rangeEnd: 5 },
        item,
        allowInteractionMode: true,
      }),
    ).toEqual({ text: "", cursor: 0, interactionMode: "plan" });

    expect(
      resolveComposerCommandSelection({
        draftMessage: "/plan",
        trigger: { rangeStart: 0, rangeEnd: 5 },
        item,
        allowInteractionMode: false,
      }),
    ).toEqual({ text: "/plan ", cursor: 6, interactionMode: null });
  });
});

describe("mobile /fork command", () => {
  const forkItems = (input: { readonly offersFork: boolean; readonly atMessageStart?: boolean }) =>
    buildComposerSlashCommandItems({
      query: "fo",
      atMessageStart: input.atMessageStart ?? true,
      hasThread: true,
      offersFork: input.offersFork,
      allowInteractionMode: true,
      selectedProviderStatus: null,
    }).filter((item) => item.id === "cmd:fork");

  it("is offered only for a forkable thread at the start of the message", () => {
    expect(forkItems({ offersFork: true })).toEqual([
      expect.objectContaining({ type: "slash-command", command: "fork", label: "/fork" }),
    ]);
    expect(forkItems({ offersFork: false })).toEqual([]);
    expect(forkItems({ offersFork: true, atMessageStart: false })).toEqual([]);
  });

  it("removes only its own token and asks the composer to fork", () => {
    const [item] = forkItems({ offersFork: true });
    if (!item) throw new Error("expected /fork");
    expect(
      resolveComposerCommandSelection({
        draftMessage: "/fo keep this",
        trigger: { rangeStart: 0, rangeEnd: 3 },
        item,
        allowInteractionMode: true,
      }),
    ).toEqual({ text: " keep this", cursor: 0, interactionMode: null, fork: true });
  });

  it("catches a typed standalone /fork in any existing thread, whatever is attached", () => {
    // Availability is not an input: an unforkable thread explains why instead of sending the text.
    const intercept = (text: string, attachmentCount = 0, inThread = true) =>
      resolveComposerSendIntercept({ text, attachmentCount, usageLimitsOffered: true, inThread });
    expect(intercept(" /fork ")).toBe("fork");
    expect(intercept("/FORK", 2)).toBe("fork");
    expect(intercept("/fork", 0, false)).toBeNull();
    expect(intercept("/fork this please")).toBeNull();
    expect(intercept("/usage-limits")).toBe("usage-limits");
    expect(intercept("/usage-limits", 1)).toBeNull();
    expect(intercept("hello")).toBeNull();
  });
  it("hides a provider's own /fork where GOAT's /fork takes the command", () => {
    const provider = {
      driver: ProviderDriverKind.make("codex"),
      showInteractionModeToggle: true,
      slashCommands: [{ name: "fork", description: "Codex fork" }],
    };
    const ids = (reservesFork: boolean) =>
      buildComposerSlashCommandItems({
        query: "fork",
        atMessageStart: true,
        hasThread: true,
        offersFork: false,
        reservesFork,
        allowInteractionMode: true,
        selectedProviderStatus: provider,
      }).map((item) => item.id);
    expect(ids(true)).toEqual([]);
    expect(ids(false)).toEqual(["pcmd:fork"]);
  });
});

it("opens thread settings and removes only the selected /model token", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const openModelPicker = vi.fn();
  const observed: { menu?: ReturnType<typeof useComposerCommandMenu> } = {};
  function Probe() {
    const [draft, setDraft] = useState("fix /mod this");
    const options = {
      draftMessage: draft,
      ownerKey: "draft",
      environmentId: null,
      projectCwd: null,
      selectedProviderStatus: null,
      hasThread: true,
      hasCompactableConversation: false,
      onChangeDraftMessage: setDraft,
      onOpenModelPicker: openModelPicker,
    };
    const menu = useComposerCommandMenu(options);
    useLayoutEffect(() => {
      observed.menu = menu;
    });
    return createElement("output", null, draft);
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(Probe)));
    await act(async () => observed.menu?.onSelectionChange({ start: 8, end: 8 }));
    const model = observed.menu?.items.find((item) => item.id === "cmd:model");
    if (!model) throw new Error("Expected the /model suggestion");
    await act(async () => observed.menu?.onSelect(model));

    expect(container.textContent).toBe("fix  this");
    expect(observed.menu?.selection).toEqual({ start: 4, end: 4 });
    expect(openModelPicker).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("/ ranks a skill whose name matches exactly above skills that only mention it", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const skill = (name: string, description: string) => ({
    name,
    description,
    path: `/skills/${name}/SKILL.md`,
    enabled: true,
  });
  const provider = {
    instanceId: "codex",
    driver: "codex",
    slashCommands: [],
    skills: [
      skill("lint", "Run lint before review"),
      skill("ship", "Open a pull request after review"),
      skill("review", "Review the current diff"),
    ],
  } as unknown as NonNullable<
    Parameters<typeof useComposerCommandMenu>[0]["selectedProviderStatus"]
  >;
  const observed: { menu?: ReturnType<typeof useComposerCommandMenu> } = {};
  function Probe() {
    const menu = useComposerCommandMenu({
      draftMessage: "/review",
      ownerKey: "draft",
      environmentId: null,
      projectCwd: null,
      selectedProviderStatus: provider,
      hasThread: true,
      hasCompactableConversation: false,
      onChangeDraftMessage: vi.fn(),
      onOpenModelPicker: vi.fn(),
    });
    useLayoutEffect(() => {
      observed.menu = menu;
    });
    return null;
  }

  const root = createRoot(document.createElement("div"));
  try {
    await act(async () => root.render(createElement(Probe)));

    expect(observed.menu?.items[0]?.id).toBe("skill:review");
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("refreshes the workspace snapshot on mount, trigger open, and cwd change without refreshing on ordinary keystrokes", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const registry = AtomRegistry.make();
  const refreshSpy = vi.spyOn(registry, "refresh");
  const provider = {
    instanceId: ProviderInstanceId.make("codex"),
    driver: ProviderDriverKind.make("codex"),
    slashCommands: [],
    skills: [],
  } as unknown as NonNullable<
    Parameters<typeof useComposerCommandMenu>[0]["selectedProviderStatus"]
  >;
  const environmentId = EnvironmentId.make("env-1");
  const observed: {
    menu?: ReturnType<typeof useComposerCommandMenu>;
    setDraft?: (value: string) => void;
    setCwd?: (value: string) => void;
  } = {};

  function Probe() {
    const [draft, setDraft] = useState("");
    const [cwd, setCwd] = useState("/repo-a");
    const menu = useComposerCommandMenu({
      draftMessage: draft,
      ownerKey: "draft",
      environmentId,
      projectCwd: cwd,
      selectedProviderStatus: provider,
      hasThread: true,
      hasCompactableConversation: false,
      onChangeDraftMessage: setDraft,
      onOpenModelPicker: vi.fn(),
    });
    useLayoutEffect(() => {
      observed.menu = menu;
      observed.setDraft = setDraft;
      observed.setCwd = setCwd;
    });
    return null;
  }

  const typeDraft = async (next: string) => {
    await act(async () => {
      observed.setDraft?.(next);
      observed.menu?.onSelectionChange({ start: next.length, end: next.length });
    });
  };

  const root = createRoot(document.createElement("div"));
  try {
    await act(async () =>
      root.render(
        createElement(RegistryContext.Provider, { value: registry }, createElement(Probe)),
      ),
    );
    expect(refreshSpy).toHaveBeenCalledTimes(1);

    for (const draft of ["h", "he", "hel", "hello"]) {
      await typeDraft(draft);
    }
    expect(refreshSpy).toHaveBeenCalledTimes(1);

    await typeDraft("hello /");
    expect(refreshSpy).toHaveBeenCalledTimes(2);

    await typeDraft("hello /rev");
    expect(refreshSpy).toHaveBeenCalledTimes(2);

    await typeDraft("hello /rev ");
    expect(refreshSpy).toHaveBeenCalledTimes(2);

    await act(async () => observed.setCwd?.("/repo-b"));
    expect(refreshSpy).toHaveBeenCalledTimes(3);
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
