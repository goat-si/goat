// @vitest-environment jsdom
// The inspector owns a global App Connections entry even when PoolPrimaryCard has no brain to render.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { closeAppConnections } from "../../app-connections/appConnectionsOpen.ts";
import { click, mountBotHome, setUpDom, tearDown, waitFor } from "../../bot-home/botHomeAppHarness.tsx";

const pool = vi.hoisted(() => ({ present: false }));

vi.setConfig({ testTimeout: 30_000 });

vi.mock("./PoolPrimaryCard.tsx", () => ({
  default: () => pool.present ? (
    <section className="bh-inspector-section" data-pool-primary="">
      <div data-primary-computer-card="">Primary computer</div>
    </section>
  ) : null,
}));

const q = (root: ParentNode, selector: string) => root.querySelector<HTMLElement>(selector);

describe("Bot Inspector App Connections footer", () => {
  beforeEach(() => {
    setUpDom();
    pool.present = false;
  });
  afterEach(() => {
    act(() => closeAppConnections());
    tearDown();
  });

  it("keeps a labelled Connectors button visible when the primary computer is absent", async () => {
    const { container } = await mountBotHome({ botId: "main" });
    const panel = await waitFor(() => q(container, '[data-bot-inspector="main"]'), "the main inspector");
    const footer = await waitFor(() => q(panel, "[data-inspector-connections-footer]"), "the inspector footer");
    const button = q(footer, '[data-app-connections-open="inspector"]')!;

    expect(q(footer, "[data-pool-primary]")).toBeNull();
    expect(button.textContent).toContain("Apps");
    expect(button.getAttribute("aria-label")).toBe("App connections");
    expect(button.parentElement).toBe(footer);

    await click(button, "App connections");
    expect(button.getAttribute("aria-expanded")).toBe("true");
  });

  it("keeps Primary computer and Connectors as footer siblings when Pool is present", async () => {
    pool.present = true;
    const { container } = await mountBotHome({ botId: "main" });
    const panel = await waitFor(() => q(container, '[data-bot-inspector="main"]'), "the main inspector");
    const footer = await waitFor(() => q(panel, "[data-inspector-connections-footer]"), "the inspector footer");
    const primary = await waitFor(() => q(footer, "[data-pool-primary]"), "Primary computer");
    const button = q(footer, '[data-app-connections-open="inspector"]')!;

    expect(primary.parentElement).toBe(footer);
    expect(button.parentElement).toBe(footer);
    expect(button.textContent).toContain("Apps");
    expect(footer.className).toContain("bh-inspector-connections-footer");
  });

  it("keeps the entry available for a non-main bot without a Pool card", async () => {
    const { container } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the Reviewer inspector");
    const footer = await waitFor(() => q(panel, "[data-inspector-connections-footer]"), "the inspector footer");

    expect(q(footer, "[data-pool-primary]")).toBeNull();
    expect(q(footer, '[data-app-connections-open="inspector"]')).not.toBeNull();
  });
});
