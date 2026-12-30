import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { useRailDestinationMeta } from "./rail.tsx";

const railMeta = (ui: unknown, setUi = vi.fn()) =>
  useRailDestinationMeta({
    artifactsAvailable: false,
    inbox: { count: 0 } as never,
    locale: "en" as never,
    setUi,
    ui: ui as never,
  } as Parameters<typeof useRailDestinationMeta>[0]);

describe("rail Pull Requests destination", () => {
  // Pull requests are built (forge): a host without its forge service shows the Pulls screen's own unavailable state
  // ("Forge integration is not enabled on this host."), never a Planned shell that says the feature is not built.
  it("opens the Pulls screen from the rail and the More popover on a host without forge, with no Planned shell", () => {
    const setUi = vi.fn();
    const meta = railMeta({ mode: "threads" }, setUi);
    expect(meta.pullRequests.live).toBe(true);
    meta.pullRequests.onOpen();
    expect(setUi).toHaveBeenCalledWith({ mode: "pulls" });
    const html = renderToStaticMarkup(createElement("div", null, meta.pullRequests.renderRailItem({})));
    expect(html).not.toContain("data-planned");
    expect(html).not.toContain("aria-disabled");
    expect(html).toContain('aria-label="Pull requests"');
  });

  // The bots' Activity feed is not built (Part 10): the rail and the More popover offer no Activity destination.
  it("offers no Activity destination", () => {
    const meta = railMeta({ mode: "threads" });
    expect(Object.keys(meta)).not.toContain("activity");
  });

  it("marks Memory and Terminals rail items as active current page when selected", () => {
    const memMeta = railMeta({ mode: "settings", settingsPath: "/settings/memory" });
    const memHtml = renderToStaticMarkup(createElement("div", null, memMeta.memory.renderRailItem({})));
    expect(memHtml).toContain('data-active="true"');
    expect(memHtml).toContain('aria-current="page"');

    const termMeta = railMeta({ mode: "terminals" });
    const termHtml = renderToStaticMarkup(createElement("div", null, termMeta.terminals.renderRailItem({})));
    expect(termHtml).toContain('data-active="true"');
    expect(termHtml).toContain('aria-current="page"');
  });
});
