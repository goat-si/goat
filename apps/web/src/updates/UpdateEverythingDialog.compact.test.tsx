// @vitest-environment jsdom
// What a person sees in a long fleet: only machines with something to update, each one line until opened.
import { act } from "react";
import { beforeEach, describe, expect, it } from "vitest";
import {
  type DialogFixture, setupDialog, applyLabel, getRowCheckbox as rowBox, machine,
} from "./__tests__/updateDialogFixtures.tsx";

let dialogFixture: DialogFixture;
beforeEach(() => {
  dialogFixture = setupDialog();
  return dialogFixture.cleanup;
});

// Rows exactly as goat2-host serializes FleetRuntimeUpdateEntry / FleetServerUpdateEntry.
const runtime = (n: number, name: string, over: Record<string, unknown> = {}) => ({
  id: "dev-cc" + n + ":" + name, host: "goat2-cc-" + n, machineLabel: "cc-" + n, runtime: name,
  kind: "provider_cli", openCodexRole: null,
  currentVersion: "0.174.0", availableVersion: "0.174.0", updateAvailable: false, selectable: false, reason: "up_to_date",
  ...over,
});
const behind = (current: string, latest: string) => ({
  currentVersion: current, availableVersion: latest, updateAvailable: true, selectable: true, reason: null,
});
const server = (n: number, over: Record<string, unknown> = {}) => ({
  id: "dev-cc" + n + ":server", host: "goat2-cc-" + n, machineLabel: "cc-" + n, platform: "linux", isLocal: false,
  kind: "host_server", currentVersion: "0.4.0", availableVersion: "0.4.0", updateAvailable: false, selectable: false,
  reason: "up_to_date", ...over,
});
// goat2-host refuses runtimes it does not install, even when a newer version exists.
const managed = {
  kind: "opencodex", currentVersion: "1.2.0", availableVersion: "1.3.0", updateAvailable: true, selectable: false,
  reason: "Managed by OpenCodex Desktop: update it with Check for Updates\u2026 in the app",
} as const;
const noFeed = { availableVersion: undefined, updateAvailable: false, selectable: false, reason: "latest_version_no_feed" } as const;
// The owner's fleet: cc-11 ... cc-15 already on Codex 0.174.0, cc-16 and cc-17 behind.
const fleet = {
  checkedAt: "2026-12-05T12:00:00.000Z",
  checkingMore: false,
  appAndServers: [server(11), server(12), server(16, { currentVersion: "0.3.0", updateAvailable: true, selectable: true, reason: null })],
  runtimes: [
    runtime(11, "codex"), runtime(12, "codex"), runtime(13, "codex"), runtime(14, "codex"), runtime(15, "codex"),
    runtime(16, "codex", behind("0.172.0", "0.174.0")),
    runtime(16, "claude", behind("2.1.0", "2.2.0")),
    runtime(16, "pi"),
    runtime(17, "codex", behind("0.173.0", "0.174.0")),
  ],
};

const openWith = (check: unknown, tab: "runtimes" | "app_and_servers" = "runtimes") => dialogFixture.openWith(check, tab);

// A person sees an element only when no ancestor is hidden.
const seen = (el: Element | null | undefined): boolean => el != null && el.closest("[hidden]") === null;
const panel = () => {
  const el = document.querySelector<HTMLElement>("[data-fleet-panel]");
  if (!el) throw new Error("expected a tab panel");
  return el;
};
const seenText = () =>
  Array.from(panel().querySelectorAll<HTMLElement>("*"))
    .filter((el) => el.children.length === 0 && seen(el))
    .map((el) => el.textContent ?? "")
    .join(" | ");
const toggle = (host: string) => {
  const el = machine(host).querySelector<HTMLButtonElement>("button[aria-expanded]");
  if (!el) throw new Error("expected a disclosure button for " + host);
  return el;
};
const groupBox = (host: string) => {
  const el = machine(host).querySelector<HTMLElement>('[data-fleet-machine-header] [data-slot="checkbox"]');
  if (!el) throw new Error("expected the machine checkbox for " + host);
  return el;
};

describe("Update dialog in a long fleet", () => {
  it("shows no row and no machine for a runtime already on the latest version", async () => {
    await openWith(fleet);

    const listed = Array.from(document.querySelectorAll("[data-fleet-machine]")).map((el) => el.getAttribute("data-fleet-machine"));
    expect(listed).toEqual(["goat2-cc-16", "goat2-cc-17"]);
    expect(document.querySelector('[data-fleet-row="dev-cc11:codex"]')).toBeNull();
    expect(document.querySelector('[data-fleet-row="dev-cc16:pi"]')).toBeNull();
    expect(document.body.textContent).not.toContain("0.174.0 \u2192 0.174.0");
    expect(seenText()).toContain("5 machines up to date");
  });

  it("starts every machine collapsed to one line with its update count, and opens it on click", async () => {
    await openWith(fleet);

    const button = toggle("goat2-cc-16");
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(button.textContent).toContain("cc-16");
    expect(button.textContent).toContain("2 updates");
    expect(toggle("goat2-cc-17").textContent).toContain("1 update");
    expect(seen(document.querySelector('[data-fleet-row="dev-cc16:codex"]'))).toBe(false);
    expect(seenText()).not.toContain("0.172.0");

    act(() => { button.click(); });
    expect(button.getAttribute("aria-expanded")).toBe("true");
    const body = document.getElementById(button.getAttribute("aria-controls") ?? "");
    expect(body).not.toBeNull();
    expect(seen(body)).toBe(true);
    expect(seen(document.querySelector('[data-fleet-row="dev-cc16:codex"]'))).toBe(true);
    expect(seenText()).toContain("0.172.0 \u2192 0.174.0");
    expect(seenText()).toContain("2.1.0 \u2192 2.2.0");
    // Opening one machine leaves the others closed.
    expect(toggle("goat2-cc-17").getAttribute("aria-expanded")).toBe("false");

    act(() => { button.click(); });
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(seen(document.querySelector('[data-fleet-row="dev-cc16:codex"]'))).toBe(false);
  });

  it("selects or clears all of one machine's updates with its own checkbox, closed or open", async () => {
    await openWith(fleet);
    // Scoped to the active Runtimes tab: counts only the 3 runtime updates (not the cc-16 server on the other tab).
    expect(applyLabel()).toBe("Update 3");

    act(() => { groupBox("goat2-cc-16").click(); });
    expect(applyLabel()).toBe("Update 1");
    expect(groupBox("goat2-cc-16").getAttribute("aria-checked")).toBe("false");
    act(() => { toggle("goat2-cc-16").click(); });
    expect(rowBox("dev-cc16:codex").getAttribute("aria-checked")).toBe("false");
    expect(rowBox("dev-cc16:claude").getAttribute("aria-checked")).toBe("false");
    expect(rowBox("dev-cc17:codex").getAttribute("aria-checked")).toBe("true");

    act(() => { rowBox("dev-cc16:claude").click(); });
    expect(groupBox("goat2-cc-16").getAttribute("aria-checked")).toBe("mixed");
    act(() => { groupBox("goat2-cc-16").click(); });
    expect(groupBox("goat2-cc-16").getAttribute("aria-checked")).toBe("true");
    expect(applyLabel()).toBe("Update 3");
  });

  it("sums up the list in one line that also selects every update", async () => {
    await openWith(fleet);

    const summary = document.querySelector<HTMLElement>("[data-fleet-select-all]");
    expect(summary?.textContent).toBe("2 machines \u00b7 3 updates");
    const all = summary?.querySelector<HTMLElement>('[data-slot="checkbox"]');
    expect(all?.getAttribute("aria-label")).toBe("Select all runtime updates");
    expect(all?.getAttribute("aria-checked")).toBe("true");

    act(() => { all?.click(); });
    expect(document.querySelector("[data-fleet-update-apply]")).toBeNull();
    expect(groupBox("goat2-cc-16").getAttribute("aria-checked")).toBe("false");
    act(() => { all?.click(); });
    expect(applyLabel()).toBe("Update 3");
  });

  it("names the up-to-date machines only when asked", async () => {
    await openWith(fleet);

    const upToDate = document.querySelector<HTMLButtonElement>("[data-fleet-up-to-date] button[aria-expanded]");
    expect(upToDate?.getAttribute("aria-expanded")).toBe("false");
    expect(seenText()).not.toContain("cc-11");
    act(() => { upToDate?.click(); });
    expect(upToDate?.getAttribute("aria-expanded")).toBe("true");
    for (const name of ["cc-11", "cc-12", "cc-13", "cc-14", "cc-15"]) expect(seenText()).toContain(name);
  });

  it("says everything is up to date when no machine has a runtime update", async () => {
    await openWith({ ...fleet, runtimes: fleet.runtimes.slice(0, 5) });

    expect(document.querySelector("[data-fleet-machine]")).toBeNull();
    expect(seenText()).toContain("All provider CLIs and OpenCodex runtimes are up to date.");
    expect(document.querySelector("[data-fleet-select-all]")).toBeNull();
  });

  it("keeps a machine listed when a check failed, but not for a runtime that never publishes a version", async () => {
    const unreachable = { ...noFeed, reason: "latest_version_feed_unreachable" };
    await openWith({
      ...fleet,
      runtimes: [runtime(11, "codex"), runtime(11, "cursor", noFeed), runtime(12, "agy", unreachable)],
    });

    const listed = Array.from(document.querySelectorAll("[data-fleet-machine]")).map((el) => el.getAttribute("data-fleet-machine"));
    expect(listed).toEqual(["goat2-cc-12"]);
    expect(toggle("goat2-cc-12").textContent).toContain("Could not check for updates.");
    act(() => { toggle("goat2-cc-12").click(); });
    expect(seenText()).toContain("Could not reach the release feed. Check again later.");
    // cc-11's Cursor cannot be checked, so cc-11 is not counted as up to date.
    expect(seenText()).not.toContain("up to date");
    expect(seenText()).toContain("1 machine has a runtime that can't be checked or updated here");
  });

  it("names machines with a runtime that cannot be checked or updated here apart from the up-to-date ones", async () => {
    await openWith({
      ...fleet,
      runtimes: [
        runtime(11, "codex"),
        runtime(12, "codex"), runtime(12, "cursor", noFeed),
        runtime(13, "codex"), runtime(13, "opencodex-desktop", managed),
      ],
    });

    expect(document.querySelector("[data-fleet-machine]")).toBeNull();
    expect(document.querySelector('[data-fleet-tab="runtimes"] [data-fleet-tab-count]')).toBeNull();
    expect(seenText()).not.toContain("All provider CLIs and OpenCodex runtimes are up to date.");
    expect(seenText()).toContain("No runtime updates found.");
    expect(seenText()).toContain("1 machine up to date");
    const unchecked = document.querySelector<HTMLButtonElement>("[data-fleet-not-checked] button[aria-expanded]");
    expect(unchecked?.textContent).toContain("2 machines have a runtime that can't be checked or updated here");
    expect(seenText()).not.toContain("Cursor publishes");

    act(() => { unchecked?.click(); });
    expect(unchecked?.getAttribute("aria-expanded")).toBe("true");
    expect(seenText()).toContain("Cursor publishes no version feed, so its latest version cannot be checked here.");
    expect(seenText()).toContain("OpenCodex Desktop");
    expect(seenText()).toContain("Managed by OpenCodex Desktop: update it with Check for Updates\u2026 in the app");
  });

  it("keeps a failed automatic update in sight on a closed machine", async () => {
    await openWith({
      ...fleet,
      runtimes: [runtime(11, "codex"), runtime(12, "codex")],
      autoUpdate: [{
        host: "goat2-cc-11",
        state: { runtimes: true, servers: true, outcome: "failed", detail: "Codex: npm ERR! network", at: "2026-12-05T11:41:00.000Z" },
      }],
    });

    expect(Array.from(document.querySelectorAll("[data-fleet-machine]")).map((el) => el.getAttribute("data-fleet-machine"))).toEqual(["goat2-cc-11"]);
    expect(seenText()).toContain("Automatic update failed: Codex: npm ERR! network");
    expect(seenText()).toContain("1 machine up to date");
  });

  it("lists OpenCodex Desktop beside OpenCodex and never counts it as an update", async () => {
    await openWith({
      ...fleet,
      runtimes: [
        runtime(16, "claude", behind("2.1.0", "2.2.0")),
        runtime(16, "opencodex-desktop", managed),
        runtime(16, "opencodex", { kind: "opencodex", ...behind("0.11.0", "0.12.0") }),
      ],
    });

    act(() => { toggle("goat2-cc-16").click(); });
    const rows = Array.from(machine("goat2-cc-16").querySelectorAll("[data-fleet-row]")).map((el) => el.getAttribute("data-fleet-row"));
    expect(rows).toEqual(["dev-cc16:opencodex", "dev-cc16:opencodex-desktop", "dev-cc16:claude"]);
    expect(document.querySelector('[data-fleet-row="dev-cc16:opencodex-desktop"]')?.textContent).toContain("OpenCodex Desktop");
    expect(toggle("goat2-cc-16").textContent).toContain("2 updates");
  });

  it("leaves servers already on the latest version out of App & servers too", async () => {
    await openWith(fleet, "app_and_servers");

    expect(document.querySelector('[data-fleet-row="dev-cc11:server"]')).toBeNull();
    expect(document.querySelector('[data-fleet-row="dev-cc16:server"]')).not.toBeNull();
    expect(seenText()).toContain("2 machines up to date");
  });
});
