// @vitest-environment jsdom
import { act, createElement, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { changeTopSections, readTopSections } from "./topSections.ts";
import { NewThreadSectionSlot } from "./NewThreadSectionSlot.tsx";
import { joinStartedThread, pendingTopSectionForStart, readPendingTopSection, setPendingTopSection } from "./newThreadSection.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups) cleanup();
  cleanups = [];
  setPendingTopSection(null);
  localStorage.clear();
  readTopSections();
});

function mount(node: React.ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  const unmount = () => { act(() => root.unmount()); host.remove(); };
  cleanups.push(() => { if (host.isConnected) unmount(); });
  return { host, unmount };
}

it("the composer banner names the section, Don't add drops it, and leaving the composer forgets it", async () => {
  setWebLocaleForTest("en");
  changeTopSections({ type: "create", title: "Release" });
  const id = readTopSections().sections[0]!.id;
  setPendingTopSection({ id, title: "Release" });
  const view = mount(createElement(StrictMode, null, createElement(NewThreadSectionSlot)));
  await act(async () => { await Promise.resolve(); });
  expect(readPendingTopSection()).toBe(id);
  await vi.waitFor(() => expect(view.host.textContent).toContain("Starting this session will add it to Release"));
  act(() => view.host.querySelector<HTMLButtonElement>("[data-new-thread-section-skip]")!.click());
  expect(readPendingTopSection()).toBeNull();
  expect(view.host.textContent).toBe("");
  act(() => setPendingTopSection({ id, title: "Release" }));
  await vi.waitFor(() => expect(view.host.textContent).toContain("Release"));
  view.unmount();
  await act(async () => { await Promise.resolve(); });
  expect(readPendingTopSection()).toBeNull();
});

it("a started thread joins the section picked before the send, local or remote", () => {
  changeTopSections({ type: "create", title: "Release" });
  const id = readTopSections().sections[0]!.id;
  setPendingTopSection({ id, title: "Release" });
  joinStartedThread(pendingTopSectionForStart(), "t-new");
  expect(readPendingTopSection()).toBeNull();
  const remote = threadKey("t-far", { nodeId: "peer" });
  joinStartedThread({ id, title: "Release" }, remote);
  joinStartedThread(null, "t-none");
  joinStartedThread({ id: "gone", title: "Gone" }, "t-gone");
  expect(readTopSections().sections[0]!.members).toEqual(["t-new", remote]);
});

it("a start sent for an earlier pick keeps a later pick of the same section", () => {
  changeTopSections({ type: "create", title: "Release" });
  const id = readTopSections().sections[0]!.id;
  setPendingTopSection({ id, title: "Release" });
  const sent = pendingTopSectionForStart();
  setPendingTopSection({ id, title: "Release" });
  joinStartedThread(sent, "t-first");
  expect(readPendingTopSection()).toBe(id);
  expect(readTopSections().sections[0]!.members).toEqual(["t-first"]);
});
