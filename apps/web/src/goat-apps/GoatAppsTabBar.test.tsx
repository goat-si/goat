// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { afterEach, expect, it } from "vitest";
import { composerDraftKeyForThread } from "../composer/composerDraftStore.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { appPageId, useAppPages } from "./appPages.ts";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import { __resetAppComposerChipsForTests, attachAppComposerChip, clearAppComposerChips, removeAppComposerChip } from "./composerAppChips.ts";
import { GoatAppFrame } from "./GoatAppFrame.tsx";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { GoatAppsTabBar } from "./GoatAppsTabBar.tsx";
import type { InstalledGoatApp } from "./types.ts";
import { goatAppHasDeviation, offeredUpdate, useUpdateChecks } from "./updateChecks.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const cleanups: Array<() => void> = [];

function mount(element: ReturnType<typeof createElement>): HTMLElement {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(element));
  cleanups.push(() => { act(() => root.unmount()); host.remove(); });
  return host;
}

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  __resetAppComposerChipsForTests();
  useAppPages.setState({ pages: {}, ended: {}, left: {}, back: {}, isSaving: false });
  goatAppsStore.reset();
});

it("removes frame header/chip badge, splits neutral vs danger banners, clears chips on dismiss/send, and flags tab deviations", () => {
  const entry = OFFICIAL_APPS_CATALOG[0]!;
  const makeApp = (o: Partial<InstalledGoatApp> = {}): InstalledGoatApp => ({
    manifest: entry.manifest, permissions: { ...entry.manifest.permissions },
    source: { kind: "catalog", repoUrl: entry.repoUrl, commitSha: entry.pinnedSha }, installedAtMs: 1, updatedAtMs: 1, ...o,
  });
  const app = makeApp(), threadId = "thr-unified-menu", ref = rightPanelThreadRef(threadId);
  useRightPanelStore.getState().openGoatApp(ref, { appId: app.manifest.id, title: "" });
  const place = scopedThreadKey(ref), pageId = appPageId(place, app.manifest.id), draftKey = composerDraftKeyForThread(threadId);
  const attached = attachAppComposerChip({ appId: app.manifest.id, kind: "frame", id: "hero", label: "Hero" }, draftKey)!;
  goatAppsStore.noteSelectionChip(pageId, "Hero", "3 layers");
  for (const slot of ["right_dock", "tab"] as const) {
    const host = mount(createElement(GoatAppFrame, { app, place, slot, visible: true, noPage: null }));
    expect([host.querySelector("header"), host.querySelector("[data-live-selection-chip]")]).toEqual([null, null]);
    expect(host.textContent).not.toMatch(/Level 1 · Sandbox|Chip:/);
  }
  removeAppComposerChip(draftKey, attached.chipKey);
  expect(goatAppsStore.getSnapshot().lastSelectionChipByPage[pageId]).toBeUndefined();
  attachAppComposerChip({ appId: app.manifest.id, kind: "frame", id: "foot", label: "Footer" }, draftKey);
  goatAppsStore.noteSelectionChip(pageId, "Footer");
  clearAppComposerChips(draftKey);
  expect(goatAppsStore.getSnapshot().lastSelectionChipByPage[pageId]).toBeUndefined();
  for (const [unsaved, role, tone] of [["no", "status", "neutral"], ["yes", "alert", "danger"]] as const) {
    act(() => useAppPages.setState({ ended: { [pageId]: { id: pageId, place, threadId, app, load: 1, unsaved } } }));
    const banner = mount(createElement(GoatAppFrame, { app, place, slot: "right_dock", visible: true, noPage: null })).querySelector(`[data-goat-app-ended="${unsaved}"]`);
    expect([banner?.getAttribute("role"), banner?.getAttribute("data-goat-app-notice-tone")]).toEqual([role, tone]);
  }
  const dev = [
    makeApp({ remix: { active: true, modifiedFiles: ["a.ts"], diffSummary: "1", updatedAtMs: 2 } }),
    makeApp({ source: { ...app.source, commitSha: entry.formerShas[0] } }),
    makeApp({ permissions: { ...app.permissions, network: true } }),
    makeApp({ notGranted: ["network"] }),
  ];
  const checks = useUpdateChecks.getState(), deviates = (each: InstalledGoatApp) => goatAppHasDeviation(each, checks);
  expect([offeredUpdate(app, checks), deviates(app), offeredUpdate(dev[1]!, checks), dev.every(deviates)]).toEqual([null, false, { kind: "release", ...entry.release }, true]);
  const cleanBar = mount(createElement(GoatAppsTabBar, { openTabIds: [app.manifest.id], activeTabId: app.manifest.id, installedById: new Map([[app.manifest.id, app]]) }));
  const devBar = mount(createElement(GoatAppsTabBar, { openTabIds: [app.manifest.id], activeTabId: null, installedById: new Map([[app.manifest.id, dev[1]!]]) }));
  expect([cleanBar.querySelector("[data-goat-app-deviation]"), cleanBar.querySelector(`[data-goat-app-overflow-trigger="${app.manifest.id}"]`) !== null, devBar.querySelector("[data-goat-app-deviation]") !== null, devBar.querySelector("[data-goat-app-overflow-trigger]")]).toEqual([null, true, true, null]);
  expect(devBar.querySelector('[role="tab"][aria-description]')?.getAttribute("aria-description")).toContain("Update");
});
