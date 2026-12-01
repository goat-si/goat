import { describe, expect, it, vi } from "vite-plus/test";
import * as NodeModule from "node:module";
import * as NodeURL from "node:url";
import { EnvironmentId } from "@goat/contracts";
import { AsyncResult } from "effect/reactivity";
import { finishHubPairing, resolveConnectHubIntent } from "../features/connection/connectHubIntent";

import {
  findLinkedRoute,
  pairingFormLinkAction,
  restoreDraftLinkState,
  shouldHandleAppLink,
  withoutPairingTarget,
} from "./appLinking";

describe("pairing links", () => {
  it("reuses the open form for a sanitized link without retaining its previous target", async () => {
    const require = NodeModule.createRequire(import.meta.url);
    const nativeRequire = NodeModule.createRequire(require.resolve("@react-navigation/native"));
    const corePath = nativeRequire.resolve("@react-navigation/core");
    const coreRequire = NodeModule.createRequire(corePath);
    const { getStateFromPath, getActionFromState } = await import(
      NodeURL.pathToFileURL(corePath).href
    );
    const { StackRouter } = await import(
      NodeURL.pathToFileURL(coreRequire.resolve("@react-navigation/routers")).href
    );
    const linking = {
      screens: {
        Home: "",
        Settings: "settings",
        SettingsEnvironmentNew: "settings/environment-new",
        ConnectionsNew: "connections/new",
      },
    };
    const router = StackRouter({});
    const options = {
      routeNames: Object.keys(linking.screens),
      routeParamList: {},
      routeGetIdList: {},
    };
    const open = router.getRehydratedState(
      {
        index: 2,
        routes: [
          { name: "Home" },
          { name: "Settings" },
          { name: "SettingsEnvironmentNew", params: { intent: "change-hub", routeFor: "old" } },
        ],
      },
      options,
    );
    const link = withoutPairingTarget(
      getStateFromPath("connections/new?pairingUrl=example&routeFor=old", linking),
    );
    const action = pairingFormLinkAction(link, open) ?? getActionFromState(link, linking);
    const next = router.getStateForAction(open, action, options);
    expect(next?.routes.map((route: { name: string }) => route.name)).toEqual([
      "Home",
      "Settings",
      "SettingsEnvironmentNew",
    ]);
    expect(next?.routes.at(-1)).toMatchObject({
      key: open.routes[2].key,
      params: { pairingUrl: "example", intent: "add-server" },
    });
    expect(next?.routes.at(-1)?.params).not.toHaveProperty("routeFor");
  });
  it.each([
    ["pair", "Pair", ""],
    ["connections/new", "ConnectionsNew", "?pairingUrl=example&autoConnect=1"],
    [
      "settings/environment-new",
      "SettingsEnvironmentNew",
      "?routeFor=old&intent=change-hub&replaceEnvironmentId=old&pairingUrl=example&autoConnect=1",
    ],
  ])("does not remove the existing hub after %s%s completes", async (path, name, query) => {
    const require = NodeModule.createRequire(import.meta.url);
    const nativeRequire = NodeModule.createRequire(require.resolve("@react-navigation/native"));
    const { getStateFromPath } = await import(
      NodeURL.pathToFileURL(nativeRequire.resolve("@react-navigation/core")).href
    );
    const state = getStateFromPath(`${path}${query}`, {
      screens: {
        Pair: "pair",
        ConnectionsNew: "connections/new",
        SettingsEnvironmentNew: "settings/environment-new",
      },
    });
    const params = findLinkedRoute(withoutPairingTarget(state), [name])?.params as
      | { intent?: string; routeFor?: string; replaceEnvironmentId?: string }
      | undefined;
    const intent = resolveConnectHubIntent({
      intent: params?.intent,
      routeFor: params?.routeFor,
      savedEnvironmentCount: 1,
    });
    const removeEnvironment = vi.fn(async () => AsyncResult.success(undefined));
    await expect(
      finishHubPairing({
        pairedEnvironmentId: EnvironmentId.make("new"),
        intent,
        replaceEnvironmentId: EnvironmentId.make(params?.replaceEnvironmentId ?? "old"),
        removeEnvironment,
      }),
    ).resolves.toEqual({ removed: false, removalFailed: false });
    expect(removeEnvironment).not.toHaveBeenCalled();
  });
  it.each([
    ["pair", "Pair"],
    ["connections/new", "ConnectionsNew"],
    ["settings/environment-new", "SettingsEnvironmentNew"],
  ])("does not let %s target or replace a saved environment", async (path, name) => {
    const require = NodeModule.createRequire(import.meta.url);
    const nativeRequire = NodeModule.createRequire(require.resolve("@react-navigation/native"));
    const { getStateFromPath } = await import(
      NodeURL.pathToFileURL(nativeRequire.resolve("@react-navigation/core")).href
    );
    const state = getStateFromPath(
      `${path}?routeFor=saved&intent=change-hub&replaceEnvironmentId=saved&pairingUrl=example`,
      {
        screens: {
          Pair: "pair",
          ConnectionsNew: "connections/new",
          SettingsEnvironmentNew: "settings/environment-new",
        },
      },
    );
    expect(findLinkedRoute(withoutPairingTarget(state), [name])?.params).toEqual({
      pairingUrl: "example",
      intent: "add-server",
    });
  });

  it("preserves ordinary pairing parameters and sanitizes nested pairing routes", () => {
    const state = {
      routes: [
        { name: "Pair", params: { pairingUrl: "example" } },
        {
          name: "Nested",
          state: { routes: [{ name: "ConnectionsNew", params: { routeFor: "saved" } }] },
        },
      ],
    };
    const result = withoutPairingTarget(state);
    expect(result?.routes[0]?.params).toEqual({ pairingUrl: "example", intent: "add-server" });
    expect(findLinkedRoute(result, ["ConnectionsNew"])?.params).toEqual({ intent: "add-server" });
  });
});

describe("shouldHandleAppLink", () => {
  it.each(["goat2://", "goat2:///", "goat2-dev://", "goat2-preview://"])(
    "ignores scheme-only URL %s",
    (url) => {
      expect(shouldHandleAppLink(url, true)).toBe(false);
    },
  );

  it.each([
    "goat2://threads/env-1/thread-1",
    "goat2://pair?pairingUrl=x",
    "goat2-dev://settings/usage?tab=limits",
    // Other apps' bare schemes (including GOAT 1) are not ours to swallow.
    "goat://",
    "t3code://",
  ])("handles path-bearing URL %s", (url) => {
    expect(shouldHandleAppLink(url, true)).toBe(true);
  });

  it.each(["goat2://expo-development-client/?url=x", "goat2://expo-sharing/anything"])(
    "ignores lifecycle URL %s",
    (url) => {
      expect(shouldHandleAppLink(url, true)).toBe(false);
    },
  );
});

describe("cloud-only deep links", () => {
  it.each([
    "goat2://connect-onboarding",
    "goat2-dev://connect-onboarding/?source=x",
    "goat2://settings/waitlist",
    "goat2://settings/auth",
    "t3code://connect-onboarding",
    "t3code-dev://connect-onboarding/?source=x",
    "t3code://settings/waitlist",
    "t3code://settings/auth",
    "exp://192.168.1.2:8081/--/settings/auth",
  ])("ignores %s without cloud config", (url) => {
    expect(shouldHandleAppLink(url, false)).toBe(false);
    expect(shouldHandleAppLink(url, true)).toBe(true);
  });

  it.each([
    "goat2://settings",
    "goat2://settings/authors",
    "goat2://pair?next=settings/auth",
    "goat2://threads/env/thread/files/scripts/connect-onboarding",
    "goat2://new/draft/files/settings/auth",
    "t3code://settings",
    "t3code://settings/authors",
    "t3code://pair?next=settings/auth",
    "t3code://threads/env/thread/files/scripts/connect-onboarding",
    "t3code://new/draft/files/settings/auth",
    "exp://192.168.1.2:8081/--/threads/env/thread/files/settings/waitlist",
  ])("still handles %s without cloud config", (url) => {
    expect(shouldHandleAppLink(url, false)).toBe(true);
  });
});

describe("draft deep links", () => {
  it("opens the old draft URL on the thread screen with its draft identity", () => {
    const draft = { projectId: "project-1", environmentId: "env-1", draftId: "draft-1" };
    expect(
      restoreDraftLinkState(
        { routes: [{ name: "Home" }, { name: "Thread", params: draft }] },
        "/new/draft?draftId=draft-1",
      ),
    ).toEqual({
      index: 1,
      routes: [{ name: "Home" }, { name: "Thread", params: { draft } }],
    });
  });

  it.each([
    ["environment", "NewTaskEnvironment"],
    ["branch", "NewTaskBranch"],
    ["files", "NewTaskFiles"],
    ["files/src/index.ts", "NewTaskFile"],
    ["attachments/attachment-1", "NewTaskAttachment"],
    ["settings", "NewTaskThreadSettings"],
  ])("restores a draft beneath its %s screen", (path, name) => {
    const params = { environmentId: "env-1", projectId: "project-1" };
    const target = { name, params };
    expect(
      restoreDraftLinkState({ routes: [{ name: "Home" }, target] }, `/new/draft/${path}`),
    ).toEqual({
      index: 2,
      routes: [{ name: "Home" }, { name: "Thread", params: { draft: params } }, target],
    });
  });

  it.each(["/new/draft", "/new/draft/branch"])("drops the checkout a %s link names", (path) => {
    const project = { environmentId: "env-1", projectId: "project-1" };
    const linked = { ...project, branch: "other", worktreePath: "/elsewhere" };
    const name = path === "/new/draft" ? "Thread" : "NewTaskBranch";
    expect(restoreDraftLinkState({ routes: [{ name, params: linked }] }, path)?.routes[0]).toEqual({
      name: "Thread",
      params: { draft: project },
    });
  });

  it("leaves live-thread and project-selection links unchanged", () => {
    const state = { routes: [{ name: "Thread", params: { threadId: "thread-1" } }] };
    expect(restoreDraftLinkState(state, "/threads/env-1/thread-1")).toBe(state);
    expect(restoreDraftLinkState(state, "/new")).toBe(state);
    expect(restoreDraftLinkState(undefined, "/new/draft")).toBeUndefined();
  });
});

describe("settings link routes", () => {
  const settingsLink = {
    routes: [
      { name: "Home" },
      { name: "Settings" },
      { name: "SettingsEnvironmentNew", params: { pairingUrl: "x", autoConnect: "1" } },
    ],
  };

  it("finds a root settings route", () => {
    expect(findLinkedRoute(settingsLink, ["SettingsEnvironmentNew"])?.params).toEqual({
      pairingUrl: "x",
      autoConnect: "1",
    });
    expect(findLinkedRoute(settingsLink, ["ConnectionsNew"])).toBeUndefined();
  });
});
