// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { isHomeInboxTabActive, useConnectionSurfaceTab } from "./connection-surface";

vi.mock("../../connection/one-hop-demand-instance", () => ({
  setMobileConnectionTab: vi.fn(),
  setMobileConnectionRoute: vi.fn(),
}));

function Page({ tab }: { tab: "bots" | "inbox" }) {
  useConnectionSurfaceTab(tab, false);
  return null;
}

it("keeps the new Inbox presence when an outgoing split page disconnects a frame later", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  try {
    act(() => root.render(<Page key="bots" tab="bots" />));
    act(() => root.render([<Page key="bots" tab="bots" />, <Page key="inbox" tab="inbox" />]));
    expect(isHomeInboxTabActive()).toBe(true);
    act(() => root.render([<Page key="inbox" tab="inbox" />]));
    expect(isHomeInboxTabActive()).toBe(true);
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
  expect(isHomeInboxTabActive()).toBe(false);
});
