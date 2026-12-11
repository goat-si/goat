// @vitest-environment jsdom
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { DEFAULT_CLIENT_SETTINGS, ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import { act, type MouseEvent } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __setClientSettingsForTests } from "../hooks/useSettings";
import { useOpenChangeRequestLink, useOpenPrLink } from "./openPullRequestLink";
import {
  selectActiveRightPanelSurface,
  selectThreadRightPanelState,
  useRightPanelStore,
} from "../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { installForgePort, type ForgePort } from "../forge/forgePort";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeForgePort(enabled: boolean): ForgePort {
  return {
    isEnabled: () => enabled,
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus: async () => {
      throw new Error("unused");
    },
    initGit: async () => { throw new Error("not used"); },
    runGitAction: async () => {
      throw new Error("unused");
    },
    getThreadPullRequest: async () => ({ pullRequest: null }),
    getPullRequest: async () => {
      throw new Error("unused");
    },
    subscribePullRequest: () => () => {},
  };
}

function makeClickEvent(overrides: Partial<{
  metaKey: boolean;
  ctrlKey: boolean;
  button: number;
  currentTarget: HTMLElement;
}> = {}) {
  const preventDefault = vi.fn();
  const stopPropagation = vi.fn();
  const event = {
    metaKey: false,
    ctrlKey: false,
    button: 0,
    currentTarget: document.createElement("button"),
    preventDefault,
    stopPropagation,
    ...overrides,
  } as unknown as MouseEvent<HTMLElement>;
  return { event, preventDefault, stopPropagation };
}

describe("openPullRequestLink seam", () => {
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-pr-link"));
  const otherRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-other"));
  let container: HTMLDivElement;
  let root: Root;
  let settingsCleanup: Disposable | null = null;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    useRightPanelStore.setState({ byThreadKey: {}, userActionRevisionByThreadKey: {}, closeRevisionByThreadKey: {} });
    installForgePort(makeForgePort(true));
    settingsCleanup = __setClientSettingsForTests({
      ...DEFAULT_CLIENT_SETTINGS,
      pullRequestLinksOpenInApp: true,
    });
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    installForgePort(null);
    settingsCleanup?.[Symbol.dispose]();
    settingsCleanup = null;
    vi.restoreAllMocks();
  });

  function mountChangeRequestOpener(ref?: ScopedThreadRef, panelRef?: ScopedThreadRef) {
    let opener: ReturnType<typeof useOpenChangeRequestLink> | null = null;
    function Harness() {
      opener = useOpenChangeRequestLink(ref, panelRef);
      return null;
    }
    act(() => {
      root.render(<Harness />);
    });
    return opener!;
  }

  function mountPrLinkOpener(ref?: ScopedThreadRef) {
    let opener: ReturnType<typeof useOpenPrLink> | null = null;
    function Harness() {
      opener = useOpenPrLink(ref);
      return null;
    }
    act(() => {
      root.render(<Harness />);
    });
    return opener!;
  }

  it("opens GitHub PR URLs in the active thread right panel and records revealUrl for anchors", () => {
    const open = mountChangeRequestOpener(threadRef);
    const { event, preventDefault, stopPropagation } = makeClickEvent();
    const url = "https://github.com/goat-si/goat/pull/7712#issuecomment-42";

    const handled = open(event, url);

    expect(handled).toBe(true);
    expect(preventDefault).toHaveBeenCalledTimes(1);
    expect(stopPropagation).toHaveBeenCalledTimes(1);
    const active = selectActiveRightPanelSurface(useRightPanelStore.getState().byThreadKey, threadRef);
    expect(active).toMatchObject({
      kind: "pull-request",
      projectId: "forge",
      host: "github.com",
      repository: "goat-si/goat",
      number: 7712,
      url,
      revealUrl: url,
    });
  });

  it("opens GitLab merge request URLs in-app and respects targetThreadRef override", () => {
    const open = mountChangeRequestOpener(threadRef);
    const { event } = makeClickEvent();
    const url = "https://gitlab.com/acme/web/-/merge_requests/19";

    const handled = open(event, url, otherRef);

    expect(handled).toBe(true);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef).isOpen).toBe(false);
    const active = selectActiveRightPanelSurface(useRightPanelStore.getState().byThreadKey, otherRef);
    expect(active).toMatchObject({
      kind: "pull-request",
      projectId: "forge",
      host: "gitlab.com",
      repository: "acme/web",
      number: 19,
      url,
    });
  });

  it("returns false for non-PR URLs, missing thread ref, disabled forge, disabled setting, or modified clicks", () => {
    const url = "https://github.com/goat-si/goat/pull/42";

    // Non-PR URL
    const open = mountChangeRequestOpener(threadRef);
    expect(open(makeClickEvent().event, "https://github.com/goat-si/goat/issues/42")).toBe(false);
    expect(open(makeClickEvent().event, "https://example.com/docs")).toBe(false);

    // Modified clicks
    expect(open(makeClickEvent({ metaKey: true }).event, url)).toBe(false);
    expect(open(makeClickEvent({ ctrlKey: true }).event, url)).toBe(false);
    expect(open(makeClickEvent({ button: 1 }).event, url)).toBe(false);

    // No threadRef / panelRef
    const openWithoutRef = mountChangeRequestOpener(undefined);
    expect(openWithoutRef(makeClickEvent().event, url)).toBe(false);

    // Forge capability disabled
    act(() => {
      installForgePort(makeForgePort(false));
    });
    const openDisabledForge = mountChangeRequestOpener(threadRef);
    expect(openDisabledForge(makeClickEvent().event, url)).toBe(false);

    // Setting disabled
    act(() => {
      installForgePort(makeForgePort(true));
      settingsCleanup?.[Symbol.dispose]();
      settingsCleanup = __setClientSettingsForTests({
        ...DEFAULT_CLIENT_SETTINGS,
        pullRequestLinksOpenInApp: false,
      });
    });
    const openDisabledSetting = mountChangeRequestOpener(threadRef);
    expect(openDisabledSetting(makeClickEvent().event, url)).toBe(false);

    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef).isOpen).toBe(false);
  });

  it("useOpenPrLink opens in-app when possible and falls back to external browser otherwise", () => {
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const url = "https://github.com/goat-si/goat/pull/99";

    const openPr = mountPrLinkOpener(threadRef);
    const normal = makeClickEvent();
    expect(openPr(normal.event, url)).toBe(true);
    expect(windowOpen).not.toHaveBeenCalled();
    expect(selectActiveRightPanelSurface(useRightPanelStore.getState().byThreadKey, threadRef)).toMatchObject({
      kind: "pull-request",
      repository: "goat-si/goat",
      number: 99,
    });

    // Modified click on a button falls back to external open and returns false
    const modifiedBtn = makeClickEvent({ metaKey: true });
    expect(openPr(modifiedBtn.event, url)).toBe(false);
    expect(modifiedBtn.preventDefault).toHaveBeenCalledTimes(1);
    expect(windowOpen).toHaveBeenCalledWith(url, "_blank", "noopener,noreferrer");

    // Modified click on an anchor lets browser native link handling proceed
    windowOpen.mockClear();
    const anchor = document.createElement("a");
    anchor.href = url;
    const modifiedAnchor = makeClickEvent({ ctrlKey: true, currentTarget: anchor });
    expect(openPr(modifiedAnchor.event, url)).toBe(false);
    expect(modifiedAnchor.preventDefault).not.toHaveBeenCalled();
    expect(windowOpen).not.toHaveBeenCalled();

    // Right click is ignored
    const rightClick = makeClickEvent({ button: 2 });
    expect(openPr(rightClick.event, url)).toBe(false);
  });
});
