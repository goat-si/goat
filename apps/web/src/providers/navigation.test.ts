import { afterEach, expect, it, vi } from "vitest";
import { canOpenProviders, openProviders, providersSearch, setProvidersOpener, takeProviderFocus } from "./navigation.ts";

afterEach(() => { setProvidersOpener(null); takeProviderFocus("", null); });

it("opens the machine it is given, over the one Settings last showed", () => {
  expect(providersSearch({ scopeMachine: "mac-b", tab: "x" }, { scopeMachine: "studio", instanceId: "claudeAgent" }))
    .toEqual({ scopeMachine: "studio", instanceId: "claudeAgent" });
});

it("null opens this machine even when Settings last showed another one", () => {
  expect(providersSearch({ scopeMachine: "mac-b" }, { scopeMachine: null, instanceId: "claudeAgent" })).toEqual({ instanceId: "claudeAgent" });
  expect(providersSearch({ scopeMachine: "mac-b" }, { scopeMachine: null, view: "add" })).toEqual({ view: "add" });
});

it("keeps the machine Settings shows when the caller names none", () => {
  expect(providersSearch({ scopeMachine: "mac-b", botId: "main" }, { instanceId: "codex" })).toEqual({ scopeMachine: "mac-b", instanceId: "codex" });
  expect(providersSearch(undefined, {})).toEqual({});
});

it("asks for focus once, for the provider and machine it opened", () => {
  const opened = vi.fn();
  setProvidersOpener(opened);
  openProviders({ scopeMachine: "studio", instanceId: "claudeAgent" });
  expect(opened).toHaveBeenCalledWith({ scopeMachine: "studio", instanceId: "claudeAgent" });
  expect(takeProviderFocus("claudeAgent", "studio")).toBe(true);
  expect(takeProviderFocus("claudeAgent", "studio")).toBe(false);
});

it("drops the request when another provider or the same provider on another machine shows first", () => {
  setProvidersOpener(() => {});
  openProviders({ scopeMachine: null, instanceId: "claudeAgent" });
  expect(takeProviderFocus("codex", null)).toBe(false);
  expect(takeProviderFocus("claudeAgent", null)).toBe(false);
  openProviders({ scopeMachine: "studio", instanceId: "claudeAgent" });
  expect(takeProviderFocus("claudeAgent", null)).toBe(false);
  expect(takeProviderFocus("claudeAgent", "studio")).toBe(false);
  openProviders({ view: "add" });
  expect(takeProviderFocus("claudeAgent", null)).toBe(false);
});

it("forgets a request the page never answered", () => {
  vi.useFakeTimers();
  try {
    setProvidersOpener(() => {});
    openProviders({ scopeMachine: "studio", instanceId: "claudeAgent" });
    vi.advanceTimersByTime(30_000);
    expect(takeProviderFocus("claudeAgent", "studio")).toBe(false);
  } finally {
    vi.useRealTimers();
  }
});

it("says a window without Settings can't open Providers", () => {
  expect(canOpenProviders()).toBe(false);
  openProviders({ instanceId: "claudeAgent" });
  expect(takeProviderFocus("claudeAgent", null)).toBe(false);
  setProvidersOpener(() => {});
  expect(canOpenProviders()).toBe(true);
});
