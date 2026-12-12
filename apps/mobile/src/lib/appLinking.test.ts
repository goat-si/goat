import { describe, expect, it, vi } from "vite-plus/test";
import * as NodeModule from "node:module";
import * as NodeURL from "node:url";
import { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { finishHubPairing, resolveConnectHubIntent } from "../features/connection/connectHubIntent";

import {
  findLinkedRoute,
  pairingFormLinkAction,
  parseWorkspaceTabLinkPath,
  restoreDraftLinkState,
  restoreWorkspaceTabLinkState,
  shouldHandleAppLink,
  withoutPairingTarget,
  workspaceTabLinkAction,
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
  it("marks identical warm pairing-link deliveries as distinct route openings (#5790)", () => {
    const link = {
      routes: [{ name: "ConnectionsNew", params: { pen: "same-payload" } }],
    } as never;
    const current = {
      key: "root",
      index: 0,
      routes: [{ key: "pair-1", name: "ConnectionsNew", params: { pen: "same-payload" } }],
    } as never;
    const first = pairingFormLinkAction(link, current);
    const second = pairingFormLinkAction(link, current);
    const firstParams = (first?.payload as { params: Record<string, unknown> }).params;
    const secondParams = (second?.payload as { params: Record<string, unknown> }).params;
    expect(first?.type).toBe("REPLACE_PARAMS");
    expect(firstParams.pen).toBe("same-payload");
    expect(firstParams.linkDelivery).toEqual(expect.any(String));
    expect(secondParams.linkDelivery).toEqual(expect.any(String));
    expect(secondParams.linkDelivery).not.toBe(firstParams.linkDelivery);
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

  it.each([
    "goat2-approve:mesh/v1?c=abcdefghijklmnopqrstuv&p=dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI&m=m1&a=a1&r=req_1234567890ab&e=2000000000",
    "goat2-approve:web/v1?s=sess_1234567890&n=abcdefghijklmnopqrstuv&p=dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI&o=https%3A%2F%2Fapp.trygoat.ai&e=2000000000",
    "goat2://approve?c=abc",
    "goat2-dev://approve/v1?c=abc",
    "goat2://mesh-join?c=abc",
    "goat2-dev://mesh-join/v1?c=abc",
    "goat2://web-login?s=abc",
    "goat2-preview://web-login/v1?s=abc",
    "exp://192.168.1.2:8081/--/approve?c=abc",
  ])("drops external approval deep link %s (Quishing T2)", (url) => {
    expect(shouldHandleAppLink(url, true)).toBe(false);
    expect(shouldHandleAppLink(url, false)).toBe(false);
  });

  // Android Custom Tabs return the OAuth redirect as an ordinary deep link, so React Navigation sees it too (iOS's
  // auth session keeps it). Routing it pushed the NotFound screen over the sign-in card after every Google sign-in.
  it.each([
    "goat2://oauth/callback?state=AbCdEfGhIjKlMnOpQrStUv&handoff=g2h_abc",
    "goat2-dev://oauth/callback?state=AbCdEfGhIjKlMnOpQrStUv&handoff=g2h_abc",
    "goat2-preview://oauth/callback?state=AbCdEfGhIjKlMnOpQrStUv&error=access_denied",
    "goat2://oauth/callback",
    "GOAT2://OAUTH/CALLBACK?state=x",
    "exp://192.168.1.2:8081/--/oauth/callback?state=x&handoff=y",
  ])("leaves the OAuth return %s to the auth session", (url) => {
    expect(shouldHandleAppLink(url, true)).toBe(false);
    expect(shouldHandleAppLink(url, false)).toBe(false);
  });

  it.each(["goat2://threads/env/thread/files/oauth/callback", "goat2://oauth/callbacks", "goat2://settings/oauth/callback"])(
    "still routes %s",
    (url) => {
      expect(shouldHandleAppLink(url, true)).toBe(true);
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

describe("workspace tab deep links (GMOB-08)", () => {
  it.each([
    ["goat2://inbox", "inbox"],
    ["goat2-dev://inbox", "inbox"],
    ["goat2-dev://threads", "threads"],
    ["goat2://bots", "bots"],
    ["goat2-dev://library", "library"],
    ["goat2-dev://settings", "settings"],
  ])("accepts top-level deep link %s", (url) => {
    expect(shouldHandleAppLink(url, false)).toBe(true);
  });

  it.each([
    ["inbox", "inbox"],
    ["/inbox/", "inbox"],
    ["inbox?from=notif", "inbox"],
    ["threads", "threads"],
    ["bots", "bots"],
    ["library", "library"],
    ["INBOX", "inbox"],
  ] as const)("maps %s to Home tab %s instead of 404 or empty Thread", async (path, expectedTab) => {
    const require = NodeModule.createRequire(import.meta.url);
    const nativeRequire = NodeModule.createRequire(require.resolve("@react-navigation/native"));
    const { getStateFromPath } = await import(
      NodeURL.pathToFileURL(nativeRequire.resolve("@react-navigation/core")).href
    );
    const linking = {
      initialRouteName: "Home",
      screens: {
        Home: { path: "", alias: ["bots", "threads", "inbox", "library"] },
        Thread: { path: "threads/:environmentId?/:threadId?", alias: ["new/draft"] },
        Settings: "settings",
        NotFound: "*",
      },
    };
    const rawState = getStateFromPath(path, linking);
    const restored = restoreWorkspaceTabLinkState(rawState, path);
    expect(restored).toEqual({
      index: 0,
      routes: [{ name: "Home", params: { tab: expectedTab } }],
    });
  });

  it("keeps deep thread links, settings links, and unknown routes intact", async () => {
    const require = NodeModule.createRequire(import.meta.url);
    const nativeRequire = NodeModule.createRequire(require.resolve("@react-navigation/native"));
    const { getStateFromPath } = await import(
      NodeURL.pathToFileURL(nativeRequire.resolve("@react-navigation/core")).href
    );
    const linking = {
      initialRouteName: "Home",
      screens: {
        Home: { path: "", alias: ["bots", "threads", "inbox", "library"] },
        Thread: { path: "threads/:environmentId?/:threadId?", alias: ["new/draft"] },
        Settings: "settings",
        NotFound: "*",
      },
    };

    expect(parseWorkspaceTabLinkPath("threads/env-1/thread-1")).toBeNull();
    const threadState = restoreWorkspaceTabLinkState(
      getStateFromPath("threads/env-1/thread-1", linking),
      "threads/env-1/thread-1",
    );
    expect(threadState?.routes.at(-1)).toMatchObject({
      name: "Thread",
      params: { environmentId: "env-1", threadId: "thread-1" },
    });

    const settingsState = restoreWorkspaceTabLinkState(
      getStateFromPath("settings", linking),
      "settings",
    );
    expect(settingsState?.routes.map((route) => route.name)).toEqual(["Home", "Settings"]);

    const unknownState = restoreWorkspaceTabLinkState(
      getStateFromPath("nonexistent/route", linking),
      "nonexistent/route",
    );
    expect(unknownState?.routes.at(-1)?.name).toBe("NotFound");
  });

  it.each([
    "threads/env-1",
    "threads/env-1/",
    "threads/env-1?source=notification",
    "threads//thread-1",
    "THREADS/env-1",
  ])("sends an incomplete thread link (%s) to the Threads tab instead of an empty thread", async (path) => {
    const require = NodeModule.createRequire(import.meta.url);
    const nativeRequire = NodeModule.createRequire(require.resolve("@react-navigation/native"));
    const { getStateFromPath } = await import(
      NodeURL.pathToFileURL(nativeRequire.resolve("@react-navigation/core")).href
    );
    const linking = {
      initialRouteName: "Home",
      screens: {
        Home: { path: "", alias: ["bots", "threads", "inbox", "library"] },
        Thread: { path: "threads/:environmentId?/:threadId?", alias: ["new/draft"] },
        Settings: "settings",
        NotFound: "*",
      },
    };
    expect(restoreWorkspaceTabLinkState(getStateFromPath(path, linking), path)).toEqual({
      index: 0,
      routes: [{ name: "Home", params: { tab: "threads" } }],
    });
  });

  it("keeps a complete thread link and a thread link with a query on the thread", async () => {
    const require = NodeModule.createRequire(import.meta.url);
    const nativeRequire = NodeModule.createRequire(require.resolve("@react-navigation/native"));
    const { getStateFromPath } = await import(
      NodeURL.pathToFileURL(nativeRequire.resolve("@react-navigation/core")).href
    );
    const linking = {
      initialRouteName: "Home",
      screens: {
        Home: { path: "", alias: ["bots", "threads", "inbox", "library"] },
        Thread: { path: "threads/:environmentId?/:threadId?", alias: ["new/draft"] },
        NotFound: "*",
      },
    };
    for (const path of ["threads/env-1/thread-1/", "threads/env-1/thread-1?turn=3"]) {
      const state = restoreWorkspaceTabLinkState(getStateFromPath(path, linking), path);
      expect(state?.routes.map((route) => route.name)).toEqual(["Home", "Thread"]);
      expect(state?.routes.at(-1)?.params).toMatchObject({
        environmentId: "env-1",
        threadId: "thread-1",
      });
    }
  });

  it.each([
    ["Home", [{ name: "Home" }]],
    ["Settings", [{ name: "Home" }, { name: "Settings" }]],
    ["SettingsAppearance", [{ name: "Home" }, { name: "Settings" }, { name: "SettingsAppearance" }]],
    [
      "Thread",
      [{ name: "Home" }, { name: "Thread", params: { environmentId: "env-1", threadId: "t-1" } }],
    ],
  ])("resets to existing root Home without duplicating it on warm link from %s", async (_label, initialRoutes) => {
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
      initialRouteName: "Home",
      screens: {
        Home: { path: "", alias: ["bots", "threads", "inbox", "library"] },
        Thread: { path: "threads/:environmentId?/:threadId?" },
        Settings: "settings",
        SettingsAppearance: "settings/appearance",
      },
    };
    const router = StackRouter({});
    const options = {
      routeNames: Object.keys(linking.screens),
      routeParamList: {},
      routeGetIdList: {},
    };
    const open = router.getRehydratedState(
      { index: initialRoutes.length - 1, routes: initialRoutes },
      options,
    );
    const link = restoreWorkspaceTabLinkState(getStateFromPath("inbox", linking), "inbox");
    const action = workspaceTabLinkAction(link, open) ?? getActionFromState(link, linking);
    const next = router.getStateForAction(open, action, options);

    expect(next?.index).toBe(0);
    expect(next?.routes).toHaveLength(1);
    expect(next?.routes[0]).toMatchObject({
      key: open.routes[0]?.key,
      name: "Home",
      params: { tab: "inbox" },
    });
  });
});
