import { describe, expect, it } from "vite-plus/test";
import type { BrowserOwnersState } from "@goat/client-runtime/goat2/browser-owners";

import {
  classifyLiveViewError,
  describeLiveViewUnavailable,
  normalizeLiveViewController,
  requiredLiveControlCapability,
  requiredPreviewFrameCapability,
  selectGoat2BrowserTabs,
} from "./liveViewStatus";

const identityGt = (source: string) => source;

describe("liveViewStatus pure helpers (P3-18)", () => {
  it("maps surface to required frame and control capabilities", () => {
    expect(requiredPreviewFrameCapability("browser")).toBe("browser_preview_frames");
    expect(requiredPreviewFrameCapability("desktop")).toBe("preview_frames");
    expect(requiredLiveControlCapability("browser")).toBe("live_view_control");
    expect(requiredLiveControlCapability("desktop")).toBe("desktop_live_view_control");
  });

  it("normalizes controller values including camelCase and hyphenated anotherViewer", () => {
    expect(normalizeLiveViewController("you")).toBe("you");
    expect(normalizeLiveViewController("agent")).toBe("agent");
    expect(normalizeLiveViewController("anotherViewer")).toBe("anotherViewer");
    expect(normalizeLiveViewController("another-viewer")).toBe("anotherViewer");
    expect(normalizeLiveViewController("none")).toBe("none");
    expect(normalizeLiveViewController(undefined)).toBe("none");
  });

  it("classifies wire and transport errors into honest unavailable reasons", () => {
    expect(classifyLiveViewError({ code: "not_authorized", message: "denied" })).toBe(
      "permission_denied",
    );
    expect(classifyLiveViewError({ code: "permission_denied", message: "denied" })).toBe(
      "permission_denied",
    );
    expect(classifyLiveViewError({ reason: "not_authorized", message: "denied" })).toBe(
      "permission_denied",
    );
    expect(classifyLiveViewError({ code: "remote_unsupported", message: "update host" })).toBe(
      "remote_unsupported",
    );
    expect(classifyLiveViewError({ reason: "remote_unsupported", message: "update host" })).toBe(
      "remote_unsupported",
    );
    expect(classifyLiveViewError({ code: "unsupported", message: "disabled" })).toBe(
      "host_unsupported",
    );
    expect(classifyLiveViewError({ reason: "not_available", message: "disabled" })).toBe(
      "host_unsupported",
    );
    expect(classifyLiveViewError({ _tag: "Goat2WireClosedError", code: 1006, reason: "" })).toBe(
      "disconnected",
    );
    expect(classifyLiveViewError({ code: "disconnected", message: "closed" })).toBe("disconnected");
    expect(classifyLiveViewError(new Error("Upstream peer not connected"))).toBe("unavailable");
    expect(classifyLiveViewError("Not connected")).toBe("unavailable");
    expect(classifyLiveViewError(new Error("boom"))).toBe("unavailable");
  });

  it("keeps the owner's live access refusals apart from a missing permission", () => {
    // A refused preview subscription (Goat2SubscriptionError) carries the reason as its code.
    expect(classifyLiveViewError({ _tag: "Goat2SubscriptionError", code: "live_access_off", message: "x" })).toBe(
      "live_access_off",
    );
    // A refused command carries code permission_denied and the live access reason.
    expect(
      classifyLiveViewError({ code: "permission_denied", reason: "live_access_view_only", message: "x" }),
    ).toBe("live_access_view_only");
    expect(classifyLiveViewError({ code: "live_access_revoked", reason: "live_access_revoked" })).toBe(
      "live_access_revoked",
    );
    expect(describeLiveViewUnavailable("live_access_off", "browser", identityGt)).toEqual({
      icon: "lock",
      message: "This machine does not share its browser tabs with other devices.",
    });
    expect(describeLiveViewUnavailable("live_access_view_only", "desktop", identityGt).message).toBe(
      "View only. This machine lets other devices watch its desktop but not control it.",
    );
    expect(describeLiveViewUnavailable("live_access_revoked", "desktop", identityGt).message).toBe(
      "Live access on this machine changed. Open the live view again.",
    );
  });

  it("maps every PreviewFrameNoPicture and host/permission reason to honest copy without generic collapse", () => {
    const cases: ReadonlyArray<readonly [string, "browser" | "desktop", string]> = [
      ["private", "browser", "Hidden for privacy while sensitive content is on screen."],
      ["paused", "browser", "A person is in control"],
      ["person_in_control", "desktop", "A person is in control"],
      ["stopped", "browser", "Live view stopped."],
      ["stopped", "desktop", "Computer use stopped"],
      ["windowGone", "browser", "This tab was closed."],
      ["windowGone", "desktop", "The window is closed."],
      ["windowUnknown", "browser", "Waiting for browser tab..."],
      ["windowUnknown", "desktop", "Waiting for the agent's window..."],
      [
        "screenRecordingNotGranted",
        "desktop",
        "Allow Screen Recording on the host to view live frames.",
      ],
      ["appNotApproved", "desktop", "This app is not approved for the agent."],
      ["host_unsupported", "browser", "Live browser view is not enabled on this host."],
      ["unsupported", "desktop", "Live view is not supported on this host."],
      [
        "remote_unsupported",
        "browser",
        "Update the paired host to view live frames from remote machines.",
      ],
      ["permission_denied", "browser", "This device does not have permission to view live frames."],
      ["disconnected", "browser", "Browser viewer stopped. Reconnect to try again."],
      ["captureFailed", "browser", "Browser viewer could not load. Reconnect to try again."],
    ];

    for (const [reason, surface, expectedMessage] of cases) {
      const described = describeLiveViewUnavailable(reason, surface, identityGt as never);
      expect(described.message).toBe(expectedMessage);
      expect(described.icon.length).toBeGreaterThan(0);
    }
  });

  it("selects open tabs deterministically (including person-owned tabs) and falls back when selected tab closes without leaking title/URL", () => {
    // Before owners.ready: preserves requested initialTabId so subscription starts immediately.
    expect(selectGoat2BrowserTabs(null, "tab-initial")).toEqual({
      tabs: [],
      activeTabId: "tab-initial",
    });

    const owners: BrowserOwnersState = {
      ready: true,
      epoch: "ep-1",
      machine: "Mac",
      tabs: {
        "tab-person": {
          type: "browser_tab_owner",
          subId: "s1",
          threadId: "t-1",
          tabId: "tab-person",
          owner: "person",
          sequence: 2,
          generation: 1,
          title: "Secret Banking",
          url: "https://bank.example.test/",
        },
        "tab-agent": {
          type: "browser_tab_owner",
          subId: "s1",
          threadId: "t-1",
          tabId: "tab-agent",
          owner: "agent",
          sequence: 1,
          generation: 1,
          title: "Secret Docs",
          url: "https://docs.example.test/",
        },
      },
      cursors: {},
    };

    // Keeps person-owned selectedTabId when open, orders agent first then person.
    const kept = selectGoat2BrowserTabs(owners, "tab-person");
    expect(kept.activeTabId).toBe("tab-person");
    expect(kept.tabs.map((t) => t.tabId)).toEqual(["tab-agent", "tab-person"]);
    expect(JSON.stringify(kept)).not.toContain("Secret Banking");
    expect(JSON.stringify(kept)).not.toContain("bank.example.test");
    expect(JSON.stringify(kept)).not.toContain("Secret Docs");

    // Closed selectedTabId falls back deterministically to the first remaining open tab.
    const fallback = selectGoat2BrowserTabs(owners, "tab-closed");
    expect(fallback.activeTabId).toBe("tab-agent");

    // Empty ready owners clears closed selectedTabId to null.
    const empty = selectGoat2BrowserTabs(
      { ready: true, epoch: "ep-1", machine: "Mac", tabs: {}, cursors: {} },
      "tab-closed",
    );
    expect(empty).toEqual({ tabs: [], activeTabId: null });
  });
});
