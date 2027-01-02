// discipline-allow: test-no-duplicate-sibling-file These jsdom checks of the store, RPC and consent UI cannot run in the Chromium bridge suite.
// discipline-allow: test-bloat-ratio One suite covers the store, RPC client, import, permissions, publish and dock modules.
// @vitest-environment jsdom
import { act, createElement, Fragment } from "react";
import { createRoot } from "react-dom/client";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  listGoatApps,
  previewGitHubApp,
  setAppsHttpTransportForTest,
  type AppsHttpTransport,
} from "./appsApi.ts";
import { AppPermissionsPanel } from "./AppPermissionsPanel.tsx";
import { appPageId, useAppPages } from "./appPages.ts";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import {
  __resetAppComposerChipsForTests,
  attachAppComposerChip,
  clearAppComposerChips,
  removeAppComposerChip,
} from "./composerAppChips.ts";
import { GitHubImportModal } from "./GitHubImportModal.tsx";
import { GoatAppDockSurface } from "./GoatAppDockSurface.tsx";
import { GoatAppFrame } from "./GoatAppFrame.tsx";
import { GoatAppPages } from "./GoatAppPages.tsx";
import { goatAppHasDeviation, goatAppHasUpdate, goatAppsStore } from "./GoatAppsStore.ts";
import { GoatAppsTabBar } from "./GoatAppsTabBar.tsx";
import { composerDraftKeyForThread } from "../composer/composerDraftStore.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { PublishRemixDrawer } from "./PublishRemixDrawer.tsx";
import type { GoatAppManifest, InstalledGoatApp } from "./types.ts";

/** An app with a program, which no catalog entry has. */
const SIDECAR = {
  id: "bridge-kit", repoUrl: "https://github.com/example/bridge-kit", pinnedSha: "d".repeat(40),
  manifest: { ...OFFICIAL_APPS_CATALOG[0].manifest, id: "bridge-kit", slug: "bridge_kit", name: "Bridge Kit", level: 2,
    runtime: { sidecar: { command: "bridge-kit", args: ["--stdio"], idleTimeoutSecs: 300 } },
    mcp: { namespace: "app.bridge_kit", tools: [{ name: "inspect_workspace", description: "Look around." }] },
  } satisfies GoatAppManifest,
};

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

/** Gives a thread the tab of an app, as opening it does, and answers the key of its panel. */
function tabOf(appId: string, threadId: string | null = null): string {
  const ref = rightPanelThreadRef(threadId);
  useRightPanelStore.getState().openGoatApp(ref, { appId, title: "" });
  return scopedThreadKey(ref);
}

function mount(element: ReturnType<typeof createElement>): HTMLElement {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(element);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return host;
}

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  setAppsHttpTransportForTest(null);
  __resetAppComposerChipsForTests();
  useAppPages.setState({ pages: {}, ended: {}, left: {}, back: {}, isSaving: false });
  goatAppsStore.reset();
  localStorage.clear();
  vi.restoreAllMocks();
});

describe("appsApi pure HTTP RPC contract (zero localStorage fake fallback)", () => {
  it("fails honestly when host HTTP endpoint is absent (never fakes success via localStorage)", async () => {
    setAppsHttpTransportForTest(null);
    const res = await listGoatApps();
    expect(res.ok).toBe(false);
    if (!res.ok) expect(res.code).toBe("host_unavailable");
  });

  it("surfaces real host non-2xx { code, message } errors and sends Bearer UI token on /api/apps/rpc/*", async () => {
    const calls: Array<{ url: string; auth: string | null; ct: string | null }> = [];
    const transport: AppsHttpTransport = {
      base: "http://127.0.0.1:4567",
      token: "ui-tok-123",
      fetcher: (async (input: RequestInfo | URL, init?: RequestInit) => {
        const headers = new Headers(init?.headers);
        calls.push({
          url: String(input),
          auth: headers.get("authorization"),
          ct: headers.get("content-type"),
        });
        return new Response(
          JSON.stringify({ code: "apps_policy_denied", message: "Apps store locked by policy" }),
          { status: 403 },
        );
      }) as unknown as typeof fetch,
    };
    const res = await listGoatApps(transport);
    expect(res).toEqual({
      ok: false,
      code: "apps_policy_denied",
      message: "Apps store locked by policy",
    });
    expect(calls).toEqual([
      {
        url: "http://127.0.0.1:4567/api/apps/rpc/list",
        auth: "Bearer ui-tok-123",
        ct: "application/json",
      },
    ]);
  });
});

describe("GitHub Import Modal (INV-03), preview_github, Level 2 Sidecar consent + bundleId, Permissions (INV-05), Publish (INV-02) & Right Dock open/close", () => {
  it("rejects non-40-char SHAs, fetches real manifest via preview_github, and follows install_github with set_permissions { sidecarConsent: true, bundleId }", async () => {
    const badSha = await previewGitHubApp({ repoUrl: "https://github.com/goat-si/goat-canvas", commitSha: "main" });
    expect(badSha.ok).toBe(false);

    const sidecar = SIDECAR;

    const rpcCalls: Array<{ path: string; body: Record<string, unknown> }> = [];
    const installed: InstalledGoatApp = {
      manifest: sidecar.manifest,
      permissions: { ...sidecar.manifest.permissions },
      source: { kind: "github", repoUrl: sidecar.repoUrl, commitSha: sidecar.pinnedSha },
      installedAtMs: 1735600000000,
      updatedAtMs: 1735600000000,
      bundleId: "bundle_v1",
      notGranted: ["sidecar"],
      sidecarConsentAccepted: false,
    };

    setAppsHttpTransportForTest({
      base: "http://127.0.0.1:4567",
      token: "ui-tok-test",
      fetcher: (async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        const path = url.slice(url.indexOf("/api/"));
        const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
        rpcCalls.push({ path, body });
        if (path === "/api/apps/rpc/preview_github") {
          return Response.json({
            preview: {
              repoUrl: sidecar.repoUrl,
              commitSha: sidecar.pinnedSha,
              manifest: sidecar.manifest,
              bundleId: "bundle_v1",
              shaVerified: true,
            },
          });
        }
        if (path === "/api/apps/rpc/install_github") {
          return Response.json({ app: installed });
        }
        if (path === "/api/apps/rpc/set_permissions") {
          return Response.json({
            app: { ...installed, sidecarConsentAccepted: true, notGranted: [] },
          });
        }
        return Response.json({ code: "not_found", message: url }, { status: 404 });
      }) as unknown as typeof fetch,
    });

    const onInstalled = vi.fn();
    const onClose = vi.fn();
    const host = mount(
      createElement(GitHubImportModal, {
        initialRepoUrl: sidecar.repoUrl,
        initialCommitSha: sidecar.pinnedSha,
        onInstalled,
        onClose,
      }),
    );

    // Wait for auto preview_github call on mount to populate the real manifest, tools, bundleId & consent card.
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(rpcCalls[0]).toEqual({
      path: "/api/apps/rpc/preview_github",
      body: { repoUrl: sidecar.repoUrl, commitSha: sidecar.pinnedSha },
    });
    expect(host.querySelector("[data-preview-tools]")?.textContent).toContain("inspect_workspace");
    expect(host.querySelector("[data-preview-bundle-id]")?.textContent).toBe("bundle_v1");
    expect(host.querySelector("[data-sidecar-consent-card]")).not.toBeNull();

    const confirmBtn = host.querySelector<HTMLButtonElement>("[data-confirm-import]");
    expect(confirmBtn?.disabled).toBe(true);

    const checkbox = host.querySelector<HTMLInputElement>("[data-sidecar-consent-checkbox]");
    act(() => {
      checkbox?.click();
    });
    expect(confirmBtn?.disabled).toBe(false);

    await act(async () => {
      confirmBtn?.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(rpcCalls[1]).toEqual({
      path: "/api/apps/rpc/install_github",
      body: { repoUrl: sidecar.repoUrl, commitSha: sidecar.pinnedSha },
    });
    expect(rpcCalls[2]).toEqual({
      path: "/api/apps/rpc/set_permissions",
      body: {
        appId: SIDECAR.id,
        sidecarConsent: true,
        bundleId: "bundle_v1",
      },
    });
    expect(onInstalled).toHaveBeenCalledWith(SIDECAR.id);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("enforces 4-way permission defaults, INV-02 publish gate, and calls /api/apps/rpc/open + /api/apps/rpc/close when mounting Right Dock", async () => {
    const canvasCatalog = OFFICIAL_APPS_CATALOG[0];
    expect(canvasCatalog?.id).toBe("goat-canvas");
    const installedApp: InstalledGoatApp = {
      manifest: canvasCatalog!.manifest,
      permissions: { ...canvasCatalog!.manifest.permissions },
      source: {
        kind: "catalog",
        repoUrl: canvasCatalog!.repoUrl,
        commitSha: canvasCatalog!.pinnedSha,
      },
      installedAtMs: 1735600000000,
      updatedAtMs: 1735600000000,
    };

    const rpcLog: string[] = [];
    setAppsHttpTransportForTest({
      base: "http://127.0.0.1:4567",
      token: "ui-tok-test",
      fetcher: (async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        rpcLog.push(url);
        if (url.endsWith("/api/apps/rpc/install_github")) {
          return Response.json({ app: installedApp });
        }
        if (url.endsWith("/api/apps/rpc/list")) {
          return Response.json({ apps: [installedApp] });
        }
        if (url.endsWith("/api/apps/rpc/open")) {
          return Response.json({
            renderUrl: "/api/artifacts/render/tok-canvas/index.html",
            expiresAt: 0,
            artifactId: "goat-canvas",
            version: 1,
            versionId: "v1",
            contentSha256: "abc",
            frameGeneration: 12,
            bridgeHandle: "handle-canvas-12",
            capabilities: { storage: true, composerChip: true, tools: true },
            composerChip: true,
            tools: true,
            app: installedApp,
          });
        }
        if (url.endsWith("/api/apps/rpc/close")) {
          return Response.json({ ok: true });
        }
        if (url.endsWith("/api/artifacts/storage/events")) {
          return new Promise<Response>((_resolve, reject) => {
            init?.signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
          });
        }
        return Response.json({ code: "not_found", message: url }, { status: 404 });
      }) as unknown as typeof fetch,
    });

    const installRes = await goatAppsStore.install({
      repoUrl: canvasCatalog!.repoUrl,
      commitSha: canvasCatalog!.pinnedSha,
    });
    expect(installRes.ok).toBe(true);
    const app = goatAppsStore.getSnapshot().installed[0] as InstalledGoatApp;

    const permsHost = mount(createElement(AppPermissionsPanel, { app }));
    expect(permsHost.querySelector('[data-permission-toggle="localAgent"]')?.getAttribute("aria-checked")).toBe("true");
    expect(permsHost.querySelector('[data-permission-toggle="bots"]')?.getAttribute("aria-checked")).toBe("false");
    expect(permsHost.querySelector('[data-permission-toggle="externalAcp"]')?.getAttribute("aria-checked")).toBe("false");
    expect(permsHost.querySelector('[data-permission-toggle="network"]')?.getAttribute("aria-checked")).toBe("false");

    const drawerHost = mount(
      createElement(PublishRemixDrawer, {
        app,
        initialTab: "publish",
        onClose: vi.fn(),
      }),
    );
    const publishBtn = drawerHost.querySelector<HTMLButtonElement>("[data-prepare-publish]");
    expect(publishBtn?.disabled).toBe(true);
    const codeOnlyCheckbox = drawerHost.querySelector<HTMLInputElement>("[data-publish-code-only-checkbox]");
    act(() => {
      codeOnlyCheckbox?.click();
    });
    expect(publishBtn?.disabled).toBe(false);

    // The dock opens a render for its frame and closes that render when it goes away.
    const dockHost = document.createElement("div");
    document.body.appendChild(dockHost);
    const dockRoot = createRoot(dockHost);
    await act(async () => {
      dockRoot.render(
        createElement(Fragment, null, createElement(GoatAppPages), createElement(GoatAppDockSurface, {
          appId: "goat-canvas",
          title: "GOAT Canvas",
          panelId: tabOf("goat-canvas", "thr-dock-test"),
          visible: true,
        })),
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    const iframe = dockHost.querySelector<HTMLIFrameElement>('iframe[data-goat-app-frame="goat-canvas"]');
    expect(iframe).not.toBeNull();
    expect(iframe?.getAttribute("src")).toBe("http://127.0.0.1:4567/api/artifacts/render/tok-canvas/index.html");
    // Strict sandbox when network: false (no allow-top-navigation, allow-popups, or allow-forms)
    expect(iframe?.getAttribute("sandbox")).toBe("allow-scripts");
    expect(rpcLog).toContain("http://127.0.0.1:4567/api/apps/rpc/open");

    // Unmounting must call /api/apps/rpc/close cleanly.
    act(() => {
      dockRoot.unmount();
    });
    dockHost.remove();
    expect(rpcLog).toContain("http://127.0.0.1:4567/api/apps/rpc/close");
  });

  it("shows after an update exactly what the host still allows and what it holds back, and names the remixed app", async () => {
    const canvasCatalog = OFFICIAL_APPS_CATALOG[0]!;
    const baseApp: InstalledGoatApp = {
      manifest: {
        ...canvasCatalog.manifest,
        remixOf: { repo: "goat-si/goat-canvas", commitSha: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678" },
      },
      permissions: { ...canvasCatalog.manifest.permissions },
      source: { kind: "github", repoUrl: canvasCatalog.repoUrl, commitSha: canvasCatalog.pinnedSha },
      installedAtMs: 1,
      updatedAtMs: 1,
    };
    const widenedApp: InstalledGoatApp = {
      ...baseApp,
      manifest: {
        ...baseApp.manifest,
        permissions: { ...baseApp.manifest.permissions, network: true, bots: true, externalAcp: true },
      },
      // The person had opened the app to outside clients before this version asked for it.
      permissions: { ...baseApp.permissions, externalAcp: true },
      notGranted: ["network", "bots"],
      source: { ...baseApp.source, commitSha: "1111111111222222222233333333334444444444" },
    };

    setAppsHttpTransportForTest({
      base: "http://127.0.0.1:4567",
      token: "ui-tok-test",
      fetcher: (async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.endsWith("/api/apps/rpc/install_github")) {
          return Response.json({ app: baseApp });
        }
        if (url.endsWith("/api/apps/rpc/update_sha")) {
          return Response.json({ app: widenedApp });
        }
        return Response.json({ code: "not_found", message: url }, { status: 404 });
      }) as unknown as typeof fetch,
    });

    await goatAppsStore.install({
      repoUrl: canvasCatalog.repoUrl,
      commitSha: canvasCatalog.pinnedSha,
    });
    const updated = await goatAppsStore.updateSha("goat-canvas", "1111111111222222222233333333334444444444");
    expect(updated.ok).toBe(true);
    if (updated.ok) {
      expect(updated.value).toEqual(widenedApp);
      const permsHost = mount(createElement(AppPermissionsPanel, { app: updated.value }));
      expect(permsHost.querySelector("[data-not-granted-banner]")).not.toBeNull();
      expect(permsHost.querySelector('[data-not-granted-item="network"]')).not.toBeNull();
      expect(permsHost.querySelector('[data-not-granted-item="bots"]')).not.toBeNull();
      expect(permsHost.querySelector('[data-permission-pending="network"]')).not.toBeNull();
      const shown = (key: string) => permsHost.querySelector('button[data-permission-toggle="' + key + '"]')?.getAttribute("aria-checked");
      expect([shown("externalAcp"), shown("network")]).toEqual(["true", "false"]);
    }

    const remixHost = mount(
      createElement(PublishRemixDrawer, {
        app: baseApp,
        initialTab: "remix",
        onClose: vi.fn(),
      }),
    );
    expect(remixHost.querySelector("[data-remix-of]")?.textContent).toContain("goat-si/goat-canvas@a1b2c3d");
    expect(remixHost.querySelector("[data-remix-empty-data-note]")).not.toBeNull();
  });
});

it("drops an installation completed after an owner switch before sidecar consent", async () => {
  const sidecar = SIDECAR;
  const pending = Promise.withResolvers<Response>();
  const calls: string[] = [];
  const request = goatAppsStore.install({
    repoUrl: sidecar.repoUrl, commitSha: sidecar.pinnedSha, bundleId: "original", acceptSidecarConsent: true,
  }, { base: "https://host.test", token: null, fetcher: async (url) => {
    calls.push(String(url));
    return pending.promise;
  } });
  goatAppsStore.reset();
  pending.resolve(Response.json({ app: { manifest: sidecar.manifest, permissions: sidecar.manifest.permissions, source: {kind:"github"}, bundleId: "original" } }));
  expect((await request).ok).toBe(false);
  expect(calls).toEqual(["https://host.test/api/apps/rpc/install_github"]);
  expect(goatAppsStore.getSnapshot().installed).toHaveLength(0);
});


it("applies agent pins and item clears only to the current app, and rejects stale bundle content", async () => {
  const manifest = OFFICIAL_APPS_CATALOG[0].manifest;
  const app = { manifest: { ...manifest, ui: { ...manifest.ui, sidebar: {} } }, bundleId: "first",
    permissions: manifest.permissions, source: { kind: "local_dir" } };
  const transport = { base: "https://host.test", token: null, fetcher: async () => Response.json({ apps: [app] }) };
  const loading = goatAppsStore.refresh(transport);
  goatAppsStore.hostEvent({ type: "goat_apps.pin_rail", appId: manifest.id, pinned: true });
  await loading;
  const installed = () => goatAppsStore.getSnapshot().installed[0];
  const event = { type: "goat_apps.sidebar", appId: manifest.id, pinned: true };
  const items = [{ id: "slot", title: "Open" }];
  goatAppsStore.hostEvent({ ...event, items });
  expect(installed()).toMatchObject({ sidebarPinned: true, railPinned: true, sidebarItems: items });
  for (const invalid of [[...items, ...items], [{ ...items[0], badgeCount: -1 }], [{ ...items[0], openSlot: "external" }]]) {
    goatAppsStore.hostEvent({ ...event, items: invalid });
    expect(installed()?.sidebarItems).toEqual(items);
  }
  goatAppsStore.hostEvent({ ...event, items: [] });
  expect(installed()?.sidebarItems).toEqual([]);
  goatAppsStore.hostEvent({ ...event, items });
  app.bundleId = "next";
  await goatAppsStore.refresh(transport);
  expect(installed()?.sidebarItems).toBeUndefined();
});

it("keeps a concurrent publication without losing a host install or removal", async () => {
  const manifest = OFFICIAL_APPS_CATALOG[0].manifest;
  const app = { manifest: { ...manifest, ui: { ...manifest.ui, sidebar: {} } }, bundleId: "canvas",
    permissions: manifest.permissions, source: { kind: "local_dir" } };
  const other = (id: string) => ({ ...app, manifest: { ...manifest, id } });
  const transport = { base: "https://host.test", token: null, fetcher: async () => Response.json({ apps: [app, other("removed")] }) };
  await goatAppsStore.refresh(transport);
  const pending = Promise.withResolvers<Response>();
  const reload = goatAppsStore.refresh({ ...transport, fetcher: () => pending.promise });
  const items = [{ id: "new", title: "From frame" }];
  goatAppsStore.publish(manifest.id, items);
  pending.resolve(Response.json({ apps: [{ ...app, sidebarItems: [] }, other("new-install")] }));
  await reload;
  const updated = goatAppsStore.getSnapshot().installed;
  expect(updated.map(item => item.manifest.id)).toEqual([manifest.id, "new-install"]);
  expect(updated[0]?.sidebarItems).toEqual(items);
});

it("shows the latest state of the host, whatever the order in which its answers come", async () => {
  const { manifest } = OFFICIAL_APPS_CATALOG[0];
  const app = (revision: number) => ({ revision, manifest, bundleId: "canvas", permissions: manifest.permissions, source: { kind: "local_dir" } });
  const list = (revision: number, ...apps: unknown[]) => ({ revision, apps });
  const answers: Array<(json: object, status?: number) => void> = [];
  setAppsHttpTransportForTest({ base: "https://host.test", token: null, fetcher: () => new Promise((resolve) => {
    answers.push((json, status = 200) => resolve(Response.json(json, { status })));
  }) });
  /** The host has done what was asked. Its answer comes when the test says so. */
  const asked = (request: Promise<unknown>) => {
    const answer = answers.pop()!;
    return (json: object) => { answer(json); return request; };
  };
  const refresh = () => asked(goatAppsStore.refresh());
  const pin = () => asked(goatAppsStore.configure(manifest.id, { method: "pin_rail", slot: "rail", pinned: true }));
  const importAgain = () => asked(goatAppsStore.install({ path: "/canvas", bundleId: "canvas" }));
  const uninstall = () => asked(goatAppsStore.uninstall(manifest.id));
  const shown = () => goatAppsStore.getSnapshot().installed.map((installed) => installed.revision);
  await refresh()(list(3, app(3)));
  // Changed again before the answers to these two came.
  const late = [pin(), importAgain()];
  await refresh()(list(5, app(5)));
  for (const answer of late) await answer({ app: app(4) });
  expect(shown()).toEqual([5]);
  // The answer overtakes a list that was read before it.
  const overtaken = refresh();
  await pin()({ app: app(6) });
  await overtaken(list(5, app(5)));
  expect(shown()).toEqual([6]);
  // Removed here, and installed again elsewhere before the answer came. The open tab belongs to the new one.
  const removal = uninstall();
  await refresh()(list(8, app(8)));
  goatAppsStore.openTab(manifest.id);
  await removal({ revision: 7 });
  expect([shown(), goatAppsStore.getSnapshot().openTabIds]).toEqual([[8], [manifest.id]]);
  // Once it is gone, here or elsewhere, nothing that was said before brings it back.
  const [pinned, listed] = [pin(), refresh()];
  await uninstall()({ revision: 9 });
  await pinned({ app: app(8) });
  await listed(list(8, app(8)));
  expect(shown()).toEqual([]);
  const installed = importAgain();
  await refresh()(list(11));
  await installed({ app: app(10) });
  expect(shown()).toEqual([]);
  await importAgain()({ app: app(12) });
  expect(shown()).toEqual([12]);
  // A list that comes late moves no app, because a panel in the sidebar that loses its place loses what was typed there.
  const other = { ...app(13), manifest: { ...manifest, id: "other" } };
  await refresh()(list(13, other, app(12)));
  const before = refresh();
  await pin()({ app: app(14) });
  await before(list(13, other, app(12)));
  expect(shown()).toEqual([13, 14]);
  // An older host gives no revisions. What it said about one app while a list was on its way counts as later.
  const older = { ...app(0), revision: undefined };
  await refresh()({ apps: [] });
  const empty = refresh();
  await importAgain()({ app: older });
  await empty({ apps: [] });
  expect(shown()).toEqual([undefined]);
  const [full, change] = [refresh(), pin()];
  await uninstall()({});
  await change({ app: older });
  await full({ apps: [older] });
  expect(shown()).toEqual([]);
  await importAgain()({ app: app(15) });
  // An open page asks its host for a new session. When the answer comes, the window shows the apps of another host.
  const opened = { renderUrl: "/api/artifacts/render/a/index.html", frameGeneration: 1, bridgeHandle: "a", capabilities: { storage: true }, app: app(90) };
  const next = () => vi.waitFor(() => { expect(answers).not.toHaveLength(0); return answers.pop()!; });
  mount(createElement(Fragment, null, createElement(GoatAppPages), createElement(GoatAppDockSurface, { appId: manifest.id, title: "", panelId: tabOf(manifest.id), visible: true })));
  (await next())(opened);
  (await next())({ code: "forbidden" }, 403);
  const renewed = await next();
  act(() => goatAppsStore.reset());
  await refresh()(list(5, app(5)));
  answers.length = 0;
  renewed(opened);
  await next();
  expect(shown()).toEqual([5]);
});

it("never reflects a sidecar refusal body in the import result or store", async () => {
  const sidecar = SIDECAR;
  const denied = "private-refusal-canary";
  const response = await goatAppsStore.install({
    repoUrl: sidecar.repoUrl, commitSha: sidecar.pinnedSha, acceptSidecarConsent: true, bundleId: "show",
  }, { base: "https://host.test", token: null, fetcher: async url => String(url).endsWith("set_permissions")
    ? Response.json({ code: "denied", message: denied }, { status: 403 })
    : Response.json({ app: { bundleId: "show", source: { kind: "github" }, manifest: sidecar.manifest, permissions: sidecar.manifest.permissions } }),
  });
  expect(response).toMatchObject({ ok: false, code: "denied", message: "The host could not complete this action." });
  expect(JSON.stringify(goatAppsStore.getSnapshot().error)).not.toContain(denied);
});

describe("Unified active-tab utility menu, frame header removal, neutral vs danger banners, and chip cleanup", () => {
  const makeInstalledApp = (overrides: Partial<InstalledGoatApp> = {}): InstalledGoatApp => {
    const entry = OFFICIAL_APPS_CATALOG[0]!;
    return {
      manifest: entry.manifest,
      permissions: { ...entry.manifest.permissions },
      source: { kind: "catalog", repoUrl: entry.repoUrl, commitSha: entry.pinnedSha },
      installedAtMs: 1,
      updatedAtMs: 1,
      ...overrides,
    };
  };

  it("omits redundant frame header, default Level 1 metadata, and duplicate chip badge in both dock and full-tab slots", () => {
    const app = makeInstalledApp();
    const place = tabOf(app.manifest.id, "thr-header-check");
    const pageId = appPageId(place, app.manifest.id);
    goatAppsStore.noteSelectionChip(pageId, "Hero Card", "3 layers");

    for (const slot of ["right_dock", "tab"] as const) {
      const host = mount(createElement(GoatAppFrame, {
        app,
        place,
        slot,
        visible: true,
        noPage: null,
      }));
      expect(host.querySelector("header")).toBeNull();
      expect(host.querySelector("[data-live-selection-chip]")).toBeNull();
      expect(host.textContent).not.toContain("Level 1 · Sandbox");
      expect(host.textContent).not.toContain("Chip:");
    }
  });

  it("renders neutral status banner for idle close and danger alert banner for unsaved-data-loss risk", () => {
    const app = makeInstalledApp();
    const place = tabOf(app.manifest.id, "thr-banner-check");
    const pageId = appPageId(place, app.manifest.id);

    act(() => {
      useAppPages.setState({
        ended: {
          [pageId]: { id: pageId, place, threadId: "thr-banner-check", app, load: 1, unsaved: "no" },
        },
      });
    });
    const neutralHost = mount(createElement(GoatAppFrame, { app, place, slot: "right_dock", visible: true, noPage: null }));
    const neutralBanner = neutralHost.querySelector("[data-goat-app-ended='no']");
    expect(neutralBanner?.getAttribute("role")).toBe("status");
    expect(neutralBanner?.getAttribute("data-goat-app-notice-tone")).toBe("neutral");

    act(() => {
      useAppPages.setState({
        ended: {
          [pageId]: { id: pageId, place, threadId: "thr-banner-check", app, load: 1, unsaved: "yes" },
        },
      });
    });
    const dangerHost = mount(createElement(GoatAppFrame, { app, place, slot: "right_dock", visible: true, noPage: null }));
    const dangerBanner = dangerHost.querySelector("[data-goat-app-ended='yes']");
    expect(dangerBanner?.getAttribute("role")).toBe("alert");
    expect(dangerBanner?.getAttribute("data-goat-app-notice-tone")).toBe("danger");
  });

  it("clears lastSelectionChipByPage when a composer chip is dismissed or cleared on send", () => {
    const app = makeInstalledApp();
    const threadId = "thr-chip-clear";
    const place = tabOf(app.manifest.id, threadId);
    const pageId = appPageId(place, app.manifest.id);
    const draftKey = composerDraftKeyForThread(threadId);

    const attached = attachAppComposerChip(
      { appId: app.manifest.id, kind: "frame", id: "hero", label: "Hero Frame" },
      draftKey,
    );
    expect(attached).not.toBeNull();
    goatAppsStore.noteSelectionChip(pageId, "Hero Frame");
    expect(goatAppsStore.getSnapshot().lastSelectionChipByPage[pageId]).toEqual({ label: "Hero Frame" });

    removeAppComposerChip(draftKey, attached!.chipKey);
    expect(goatAppsStore.getSnapshot().lastSelectionChipByPage[pageId]).toBeUndefined();

    attachAppComposerChip({ appId: app.manifest.id, kind: "frame", id: "footer", label: "Footer" }, draftKey);
    goatAppsStore.noteSelectionChip(pageId, "Footer");
    expect(goatAppsStore.getSnapshot().lastSelectionChipByPage[pageId]).toEqual({ label: "Footer" });

    clearAppComposerChips(draftKey);
    expect(goatAppsStore.getSnapshot().lastSelectionChipByPage[pageId]).toBeUndefined();
  });

  it("computes monochrome deviation state strictly on non-default conditions and mirrors it on GoatAppsTabBar", () => {
    const clean = makeInstalledApp();
    expect(goatAppHasUpdate(clean)).toBe(false);
    expect(goatAppHasDeviation(clean)).toBe(false);

    const withRemix = makeInstalledApp({
      remix: { active: true, modifiedFiles: ["src/app.ts"], diffSummary: "1 file", updatedAtMs: 2 },
    });
    const withUpdate = makeInstalledApp({
      source: { ...clean.source, latestSha: "b".repeat(40) },
    });
    const withNetwork = makeInstalledApp({
      permissions: { ...clean.permissions, network: true },
    });
    const withPending = makeInstalledApp({ notGranted: ["network"] });

    expect(goatAppHasUpdate(withUpdate)).toBe(true);
    for (const deviated of [withRemix, withUpdate, withNetwork, withPending]) {
      expect(goatAppHasDeviation(deviated)).toBe(true);
    }

    const cleanHost = mount(createElement(GoatAppsTabBar, {
      openTabIds: [clean.manifest.id],
      activeTabId: clean.manifest.id,
      installedById: new Map([[clean.manifest.id, clean]]),
    }));
    expect(cleanHost.querySelector("[data-goat-app-deviation]")).toBeNull();
    expect(cleanHost.querySelector(`[data-goat-app-overflow-trigger="${clean.manifest.id}"]`)).not.toBeNull();

    const deviatedHost = mount(createElement(GoatAppsTabBar, {
      openTabIds: [withUpdate.manifest.id],
      activeTabId: null,
      installedById: new Map([[withUpdate.manifest.id, withUpdate]]),
    }));
    expect(deviatedHost.querySelector("[data-goat-app-deviation]")).not.toBeNull();
    expect(deviatedHost.querySelector("[data-goat-app-overflow-trigger]")).toBeNull();
  });
});