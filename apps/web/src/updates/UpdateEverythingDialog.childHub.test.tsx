// @vitest-environment jsdom
// A Child that reads the fleet through its Pen Hub (Option C): its own rows, the Hub's rows marked as the Hub, the
// siblings as the Hub saw them; one calm notice when the Hub cannot answer; and a runtime that needs a sign-in shown
// apart from the machine's automatic-update result.
import { act } from "react";
import { beforeEach, describe, expect, it } from "vitest";
import { setWebLocaleForTest, type WebLocale } from "../i18n/index.ts";
import {
  type DialogFixture, setupDialog, el,
} from "./__tests__/updateDialogFixtures.tsx";

let dialogFixture: DialogFixture;
beforeEach(() => {
  dialogFixture = setupDialog({ localeOnOpen: true });
  return dialogFixture.cleanup;
});

const HUB = "goat2-pen-mbp-hub";
const SIB = "goat2-pen-lidge";
const behind = { currentVersion: "0.1.0-nightly.20261215.1", availableVersion: "0.1.0-nightly.20261216.2", updateAvailable: true, selectable: true };
const server = (id: string, host: string, label: string, over: Record<string, unknown> = {}) => ({
  id, host, machineLabel: label, platform: "darwin-arm64", isLocal: host === "local", kind: "host_server", ...behind, ...over,
});
const runtime = (id: string, host: string, label: string, name: string, over: Record<string, unknown> = {}) => ({
  id, host, machineLabel: label, runtime: name, kind: "provider_cli", openCodexRole: null,
  currentVersion: "0.177.0", availableVersion: "0.178.0", updateAvailable: true, selectable: true, ...over,
});
const thisMachine = {
  appAndServers: [server("local:server", "local", "This machine")],
  runtimes: [runtime("local:codex", "local", "This machine", "codex")],
};
// As goat2-host answers on a Child (fleet_hub.rs key_hub_view): the Hub's own rows keyed to the Hub and marked
// `isHome`, a sibling's rows as the Hub keyed them.
const throughHub = {
  checkedAt: "2026-12-16T10:00:00.000Z",
  checkingMore: false,
  appAndServers: [
    ...thisMachine.appAndServers,
    server("dev-hub:server", HUB, "mbp-hub", { isHome: true }),
    server("dev-lidge:server", SIB, "lidge", { platform: "linux-x64" }),
  ],
  runtimes: [
    ...thisMachine.runtimes,
    runtime("dev-hub:codex", HUB, "mbp-hub", "codex"),
    runtime("dev-lidge:codex", SIB, "lidge", "codex"),
  ],
};
const hubOut = (reason: "hub_unreachable" | "hub_too_old") => ({
  checkedAt: "2026-12-16T10:00:00.000Z",
  checkingMore: false,
  ...thisMachine,
  errors: [{ host: HUB, reason, error: "mbp-hub is this fleet's Hub and cannot be reached over Pen: offline." }],
});

function openWith(check: unknown, tab: "app_and_servers" | "runtimes", locale: WebLocale = "en") {
  setWebLocaleForTest(locale);
  return dialogFixture.openWith(check, tab);
}

const checkbox = (rowId: string) => el('[data-fleet-row="' + rowId + '"] [role="checkbox"]');

describe("UpdateEverythingDialog on a Child that reads the fleet through its Hub", () => {
  it("lists this machine once, the Hub as the Hub, and lets the Hub's server be picked while this machine is behind", async () => {
    await openWith(throughHub, "app_and_servers");
    expect(document.querySelectorAll('[data-fleet-row="local:server"]')).toHaveLength(1);
    const hub = el('[data-fleet-row="dev-hub:server"]');
    expect(hub.textContent).toContain("mbp-hub");
    expect(hub.textContent).toContain("Home");
    expect(hub.querySelector("[data-hub-first-blocked]")).toBeNull();
    expect(checkbox("dev-hub:server").hasAttribute("disabled")).toBe(false);
    // A sibling waits for the Hub, as on the Hub itself.
    expect(el('[data-fleet-row="dev-lidge:server"]').querySelector("[data-hub-first-blocked]")).not.toBeNull();
    expect(document.querySelectorAll("[data-fleet-host-notice]")).toHaveLength(0);
  });

  it("shows one calm notice when the Hub cannot be reached, and checks the Hub again from it", async () => {
    const transport = await openWith(hubOut("hub_unreachable"), "app_and_servers");
    const notices = document.querySelectorAll<HTMLElement>("[data-fleet-host-notice]");
    expect(notices).toHaveLength(1);
    const notice = notices[0]!;
    expect(notice.getAttribute("data-fleet-host-reason")).toBe("hub_unreachable");
    expect(notice.getAttribute("role")).toBe("status");
    expect(notice.textContent).toContain(
      "This machine sees the rest of the fleet through mbp-hub, its Hub, which cannot be reached right now. Only this machine is shown; check again.",
    );
    expect(notice.textContent).not.toContain("offline.");
    expect(el('[data-fleet-row="local:server"]').textContent).toContain("GOAT server");
    // The Hub answers for every other machine: its Retry checks the whole fleet again.
    act(() => { notice.querySelector<HTMLButtonElement>("button")?.click(); });
    expect(transport.checks().at(-1)).toMatchObject({ force: true });
    expect(transport.checks().at(-1)?.["hosts"]).toBeUndefined();
  });

  it("lets a sibling be picked once the Hub is current, even while this machine is behind", async () => {
    await openWith({
      ...throughHub,
      appAndServers: throughHub.appAndServers.map((item) =>
        item.id === "dev-hub:server" ? { ...item, currentVersion: item.availableVersion, updateAvailable: false, selectable: false, reason: "up_to_date" } : item,
      ),
    }, "app_and_servers");
    expect(el('[data-fleet-row="dev-lidge:server"]').querySelector("[data-hub-first-blocked]")).toBeNull();
    expect(checkbox("dev-lidge:server").hasAttribute("disabled")).toBe(false);
  });

  it("says when the Hub runs an older GOAT 2, in the person's language", async () => {
    await openWith(hubOut("hub_too_old"), "app_and_servers");
    expect(el('[data-fleet-host-reason="hub_too_old"]').textContent).toContain(
      "mbp-hub, this fleet's Hub, runs an older GOAT 2 that cannot share the fleet's updates.",
    );
  });

  it("words the Hub notice in Korean", async () => {
    await openWith(hubOut("hub_unreachable"), "app_and_servers", "ko");
    expect(el('[data-fleet-host-reason="hub_unreachable"]').textContent).toContain(
      "이 기기는 허브인 mbp-hub을(를) 통해 나머지 기기를 확인하는데, 지금은 허브에 연결할 수 없어요.",
    );
  });

  it("keeps the Hub's line calm on the Runtimes tab too", async () => {
    await openWith(hubOut("hub_unreachable"), "runtimes");
    const hub = el('[data-fleet-machine="' + HUB + '"]');
    expect(hub.textContent).toContain("Only this machine is shown; check again.");
    expect(hub.querySelector('[role="alert"]')).toBeNull();
  });

  it("keeps a runtime that needs a sign-in apart from this machine's automatic-update result", async () => {
    await openWith({
      ...throughHub,
      autoUpdate: [{
        host: "local",
        state: {
          runtimes: true, servers: true, outcome: "updated", detail: "Antigravity 1.5.31 → 1.5.32", at: "2026-12-16T09:40:00.000Z",
          needsPerson: "Cursor: Not signed in on that machine: sign in there first (Cursor Agent: agent login), then update it again",
        },
      }],
    }, "runtimes");
    const header = el('[data-fleet-machine="local"]');
    expect(header.querySelector('[data-fleet-auto-update="updated"]')?.textContent).toContain("Antigravity 1.5.31 → 1.5.32");
    expect(header.querySelector('[data-fleet-auto-update="failed"]')).toBeNull();
    expect(header.textContent).not.toContain("Automatic update failed");
    expect(header.querySelector("[data-fleet-auto-update-needs-person]")?.textContent).toBe(
      "Waiting for you: Cursor: Not signed in on that machine: sign in there first (Cursor Agent: agent login), then update it again",
    );
  });
});
