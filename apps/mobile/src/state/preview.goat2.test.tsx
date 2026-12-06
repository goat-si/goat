// @vitest-environment jsdom
import * as Option from "effect/Option";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import type { BrowserOwnersState } from "@goat/client-runtime/goat2/browser-owners";

const mocks = vi.hoisted(() => ({
  isGoat2: true,
  owners: null as BrowserOwnersState | null,
  atomValues: new Map<unknown, unknown>(),
  usedAtoms: [] as unknown[],
  queriedAtoms: [] as unknown[],
  ownersCalls: [] as Array<{ environmentId: string; threadId: string; enabled: boolean }>,
  reset() {
    this.isGoat2 = true;
    this.owners = null;
    this.atomValues.clear();
    this.usedAtoms = [];
    this.queriedAtoms = [];
    this.ownersCalls = [];
  },
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: unknown) => {
    mocks.usedAtoms.push(atom);
    return mocks.atomValues.get(atom) ?? { tabs: [], loaded: false };
  },
}));

vi.mock("../connection/runtime", () => ({
  connectionAtomRuntime: {
    atom: () => ({}),
    fn: () => ({}),
  },
}));

vi.mock("./atom-registry", () => ({
  appAtomRegistry: { set: vi.fn() },
}));

vi.mock("@goat/client-runtime/state/preview", () => ({
  createPreviewEnvironmentAtoms: () => ({
    list: () => ({}),
    events: () => ({}),
    adjust: { permissionAtom: () => ({}) },
    resize: { permissionAtom: () => ({}) },
    close: { permissionAtom: () => ({}) },
  }),
}));

vi.mock("./goat2PhoneCapabilities", () => ({
  useGoat2BrowserOwners: (environmentId: string, threadId: string, enabled: boolean) => {
    mocks.ownersCalls.push({ environmentId, threadId, enabled });
    return enabled ? mocks.owners : null;
  },
}));

vi.mock("./query", () => ({
  useEnvironmentQuery: (atom: unknown) => {
    mocks.queriedAtoms.push(atom);
    return { data: null, error: null, refresh: vi.fn() };
  },
}));

vi.mock("./session", () => ({
  environmentSession: {
    preparedConnectionValueAtom: () => ({}),
  },
  useEnvironmentIsGoat2Pen: () => mocks.isGoat2,
  usePreparedConnection: () => Option.none(),
}));

import {
  goat2OwnersToBrowserTabs,
  usePreviewStreamAccess,
  useThreadServerBrowserTabCount,
  useThreadServerBrowserTabs,
} from "./preview";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("mobile preview state GOAT 2 unification (FA-P0-3)", () => {
  beforeEach(() => {
    mocks.reset();
  });

  it("projects GOAT 2 browser owners into Rule-6-safe PreviewSessionSnapshots without URL or title", () => {
    const threadId = ThreadId.make("t-1");
    expect(goat2OwnersToBrowserTabs(threadId, null)).toEqual({ tabs: [], loaded: false });
    expect(
      goat2OwnersToBrowserTabs(threadId, {
        ready: false,
        epoch: null,
        machine: "",
        tabs: {},
        cursors: {},
      }),
    ).toEqual({ tabs: [], loaded: false });

    const projected = goat2OwnersToBrowserTabs(threadId, {
      ready: true,
      epoch: "ep-1",
      machine: "Mac",
      tabs: {
        "tab-agent": {
          type: "browser_tab_owner",
          subId: "sub-1",
          threadId: "t-1",
          tabId: "tab-agent",
          owner: "agent",
          sequence: 1,
          generation: 1,
          title: "Private Secret Title",
          url: "https://internal.example.test/billing",
        },
        "tab-user": {
          type: "browser_tab_owner",
          subId: "sub-1",
          threadId: "t-1",
          tabId: "tab-user",
          owner: "user",
          sequence: 2,
          generation: 1,
          title: "User Tab",
          url: "https://user.example.test",
        },
      },
      cursors: {},
    });

    expect(projected.loaded).toBe(true);
    expect(projected.tabs).toHaveLength(1);
    expect(projected.tabs[0]?.tabId).toBe("tab-agent");
    expect(projected.tabs[0]?.runtime).toBe("server");
    expect(projected.tabs[0]?.navStatus).toEqual({ _tag: "Idle" });
    const serialized = JSON.stringify(projected);
    expect(serialized).not.toContain("Private Secret Title");
    expect(serialized).not.toContain("internal.example.test");
  });

  it("uses GOAT 2 browser owners and skips legacy preview atoms and stream tickets on GOAT 2 Pen", () => {
    mocks.isGoat2 = true;
    mocks.owners = {
      ready: true,
      epoch: "ep-1",
      machine: "Mac",
      tabs: {
        "tab-1": {
          type: "browser_tab_owner",
          subId: "sub-1",
          threadId: "t-1",
          tabId: "tab-1",
          owner: "agent",
          sequence: 1,
          generation: 1,
          title: "Hidden",
          url: "https://hidden.example.test",
        },
        "tab-2": {
          type: "browser_tab_owner",
          subId: "sub-1",
          threadId: "t-1",
          tabId: "tab-2",
          owner: "user",
          sequence: 2,
          generation: 1,
        },
      },
      cursors: {},
    };

    const envId = EnvironmentId.make("env-goat2");
    const threadId = ThreadId.make("t-1");
    const observed: {
      tabs: ReturnType<typeof useThreadServerBrowserTabs> | null;
      count: number;
      access: ReturnType<typeof usePreviewStreamAccess> | null;
    } = {
      tabs: null,
      count: -1,
      access: null,
    };

    function Probe() {
      observed.tabs = useThreadServerBrowserTabs({ environmentId: envId, threadId, enabled: true });
      observed.count = useThreadServerBrowserTabCount({
        environmentId: envId,
        threadId,
        enabled: true,
      });
      observed.access = usePreviewStreamAccess(envId);
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe />);
    });

    expect(observed.tabs?.loaded).toBe(true);
    expect(observed.tabs?.tabs.map((tab) => tab.tabId)).toEqual(["tab-1"]);
    expect(observed.count).toBe(1);
    expect(observed.access?.access).toBeNull();
    expect(observed.access?.error).toBeNull();
    // On GOAT 2 Pen, useEnvironmentQuery receives null so zero v1 /api/preview/stream tickets are requested.
    expect(mocks.queriedAtoms).toEqual([null]);
    expect(mocks.ownersCalls.every((call) => call.enabled)).toBe(true);

    act(() => root.unmount());
  });

  it("enables GOAT 2 browser tab count badge via goat2Enabled even when v1 serverBrowser enabled is false (R3B-P1-3)", () => {
    mocks.isGoat2 = true;
    mocks.owners = {
      ready: true,
      epoch: "ep-1",
      machine: "Mac",
      tabs: {
        "tab-1": {
          type: "browser_tab_owner",
          subId: "sub-1",
          threadId: "t-1",
          tabId: "tab-1",
          owner: "agent",
          sequence: 1,
          generation: 1,
        },
        "tab-2": {
          type: "browser_tab_owner",
          subId: "sub-1",
          threadId: "t-1",
          tabId: "tab-2",
          owner: "agent",
          sequence: 2,
          generation: 1,
        },
      },
      cursors: {},
    };

    const envId = EnvironmentId.make("env-goat2");
    const threadId = ThreadId.make("t-1");
    const observed = { activeCount: -1, draftCount: -1 };

    function Probe() {
      observed.activeCount = useThreadServerBrowserTabCount({
        environmentId: envId,
        threadId,
        enabled: false,
        goat2Enabled: true,
      });
      observed.draftCount = useThreadServerBrowserTabCount({
        environmentId: envId,
        threadId,
        enabled: false,
        goat2Enabled: false,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe />);
    });

    expect(observed.activeCount).toBe(2);
    expect(observed.draftCount).toBe(0);

    act(() => root.unmount());
  });
});
