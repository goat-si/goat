import { expect, test, type Page, type Route } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

// Track C-2: Settings > Machines takes a machine out of scheduling and back through the host's live cordon and drain
// (machine.cordon / uncordon / drain / complete_drain, POST /api/fleet/*). The fake host has no HTTP surface, so the test
// stands in for the desktop preload's host endpoint (window.goat2Host, which hostHttpBase reads live) once the fake host
// is up, and answers /api/fleet/* as goat2-host does. Light and dark captures go to e2e/out for the PR.
const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });
const HOST = "http://127.0.0.1:59321";

function serveFleetHttp(page: Page) {
  const states: Record<string, string> = {};
  const posts: string[] = [];
  const cors = { "access-control-allow-origin": "*", "access-control-allow-headers": "authorization, content-type", "access-control-allow-methods": "GET, POST, OPTIONS" };
  void page.route(HOST + "/**", async (route: Route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (request.method() === "OPTIONS") return route.fulfill({ status: 204, headers: cors });
    if (path === "/api/fleet/drain-state") return route.fulfill({ status: 200, headers: cors, json: { drainStates: { ...states } } });
    const action = path.replace("/api/fleet/", "");
    if (request.method() === "POST" && ["cordon", "uncordon", "drain", "complete-drain"].includes(action)) {
      const { nodeId } = request.postDataJSON() as { nodeId: string };
      posts.push(action + ":" + nodeId);
      const next = action === "cordon" ? "cordoned" : action === "uncordon" ? "active" : action === "drain" ? "draining" : "drained";
      if (next === "active") delete states[nodeId];
      else states[nodeId] = next;
      return route.fulfill({ status: 200, headers: cors, json: { status: "ok", value: { nodeId, drainState: next, fleetWide: true } } });
    }
    return route.fulfill({ status: 404, headers: cors, json: {} });
  });
  return posts;
}

for (const theme of ["light", "dark"] as const) {
  test("Settings > Machines cordons, drains and resumes a machine through the host (" + theme + ")", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 860 });
    await page.addInitScript((mode) => window.localStorage.setItem("goat2:theme", mode), theme);
    await page.goto("/?fake=1");
    await page.waitForFunction(() => "__goat2FakeHost" in window);
    const posts = serveFleetHttp(page);
    await page.evaluate((wsUrl) => {
      const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost;
      host.showFleetSnapshot({ machines: [
        { status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" } },
        { status: { machine: { nodeId: "studio", name: "Studio" }, state: "online", enabled: true, link: { phase: "connected" }, path: "direct" } },
      ] });
      (window as unknown as { goat2Host: unknown }).goat2Host = { getHostEndpoint: () => ({ wsUrl, token: "ui-token" }) };
    }, HOST.replace("http:", "ws:"));

    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Machines", exact: true }).click();
    await page.getByRole("navigation", { name: "Machines" }).getByRole("button", { name: /Studio/ }).click();
    const detail = page.locator('[data-settings-page="machines"]');
    const scheduling = detail.locator("[data-machine-scheduling]");
    await expect(scheduling).toHaveAttribute("data-machine-scheduling", "active");
    await expect(scheduling).toContainText("Accepting new runs");

    await scheduling.getByRole("button", { name: "Cordon" }).click();
    await expect(scheduling).toHaveAttribute("data-machine-scheduling", "cordoned");
    await scheduling.getByRole("button", { name: "Uncordon" }).click();
    await expect(scheduling).toHaveAttribute("data-machine-scheduling", "active");
    await scheduling.getByRole("button", { name: "Drain" }).click();
    await expect(scheduling).toHaveAttribute("data-machine-scheduling", "draining");
    await expect(scheduling.getByRole("button", { name: "Finish drain" })).toBeVisible();
    await expect(scheduling.getByRole("button", { name: "Cancel drain" })).toBeVisible();
    await page.mouse.move(5, 5);
    await scheduling.scrollIntoViewIfNeeded();
    await detail.screenshot({ path: join(out, "machines-scheduling-" + theme + ".png") });
    await scheduling.getByRole("button", { name: "Finish drain" }).click();
    await expect(scheduling).toHaveAttribute("data-machine-scheduling", "drained");
    await scheduling.getByRole("button", { name: "Resume scheduling" }).click();
    await expect(scheduling).toHaveAttribute("data-machine-scheduling", "active");
    expect(posts).toEqual(["cordon:studio", "uncordon:studio", "drain:studio", "complete-drain:studio", "uncordon:studio"]);
  });
}
