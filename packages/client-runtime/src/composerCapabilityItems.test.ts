import { describe, expect, it } from "vite-plus/test";
import { formatComposerContextReference } from "@goat2/shared/composerContextReferences";
import {
  appCapabilityContextRecord,
  turnCapabilityContextRecord,
} from "@goat2/shared/turnCapabilities";

import {
  appChipIconResource,
  appChipIcons,
  composerCapabilityDetail,
  composerThreadMayRunUnattended,
  COMPOSER_APP_ITEM_LIMIT,
  matchComposerAppItems,
  matchComposerCapabilityItems,
  turnCapabilityAvailability,
  type ComposerCapabilityContext,
} from "./composerCapabilityItems.ts";

const ready: ComposerCapabilityContext = {
  interactionMode: "default",
  providerDrivers: ["codex"],
  mayRunUnattended: false,
  computerUse: {
    enabled: true,
    status: {
      platform: "darwin",
      running: false,
      display: { capability: "available", reason: "", display: "console" },
    },
  },
};
const status = (overrides: object) => ({
  ...ready,
  computerUse: {
    enabled: true,
    status: { platform: "linux" as const, running: false, ...overrides },
  },
});

describe("composer capability entries", () => {
  it("offers fx computer use while preserving plan, disabled-host and unattended availability", () => {
    const fx = { ...ready, providerDrivers: ["fx"] };
    expect(matchComposerCapabilityItems("computer", fx)[0]?.availability).toEqual({
      state: "available",
      note: null,
    });
    expect(
      turnCapabilityAvailability("computer-use", { ...fx, interactionMode: "plan" }),
    ).toMatchObject({
      state: "unavailable",
      setup: false,
    });
    expect(
      turnCapabilityAvailability("computer-use", {
        ...fx,
        computerUse: { enabled: false, status: { platform: "darwin", running: false } },
      }),
    ).toMatchObject({ state: "unavailable", setup: true });
    expect(turnCapabilityAvailability("computer-use", { ...fx, mayRunUnattended: true })).toEqual({
      state: "available",
      note: "This thread can run unattended, so a person approves computer use first.",
    });
  });

  it("offers Computer and Browser on a bare @ and filters by what was typed", () => {
    expect(matchComposerCapabilityItems("", ready).map((item) => item.label)).toEqual([
      "Computer",
      "Browser",
    ]);
    expect(matchComposerCapabilityItems("bro", ready).map((item) => item.capability)).toEqual([
      "browser",
    ]);
    expect(matchComposerCapabilityItems("desk", ready).map((item) => item.capability)).toEqual([
      "computer-use",
    ]);
    expect(matchComposerCapabilityItems("src/", ready)).toEqual([]);
  });

  it.each([
    ["plan mode", { ...ready, interactionMode: "plan" as const }, false],
    ["a provider that runs elsewhere", { ...ready, providerDrivers: ["cursorCloud"] }, false],
    [
      "only fanout targets that run elsewhere",
      { ...ready, providerDrivers: ["cursorCloud", "muse"] },
      false,
    ],
    ["an unsupported platform", status({ platform: "other" }), false],
    [
      "no usable screen",
      status({ display: { capability: "unavailable", reason: "No graphical session." } }),
      true,
    ],
    [
      "computer use turned off",
      { ...ready, computerUse: { ...ready.computerUse!, enabled: false } },
      true,
    ],
    ["a failed host check", { ...ready, computerUse: { error: "connection lost" } }, true],
  ])(
    "is unavailable with %s, and offers setup only where Settings can fix it",
    (_, context, setup) => {
      const availability = turnCapabilityAvailability("computer-use", context);
      expect(availability.state).toBe("unavailable");
      expect(availability.state === "unavailable" && availability.setup).toBe(setup);
      expect(turnCapabilityAvailability("browser", context).state).toBe("available");
    },
  );

  it("is checking, not unavailable or ready, until the first host check answers", () => {
    const [computer] = matchComposerCapabilityItems("", { ...ready, computerUse: null });
    expect(computer?.availability).toEqual({ state: "checking" });
    expect(composerCapabilityDetail(computer!)).toBe("Checking this host…");
  });

  it("runs with limited support and says what is limited", () => {
    const limited = status({
      display: { capability: "partial", reason: "Wayland limits which apps it can use." },
    });
    expect(turnCapabilityAvailability("computer-use", limited)).toEqual({
      state: "available",
      note: "Wayland limits which apps it can use.",
    });
    expect(turnCapabilityAvailability("computer-use", ready)).toEqual({
      state: "available",
      note: null,
    });
  });

  it("shows the owning host's unavailability reason when platform is other", () => {
    const withReason = status({
      platform: "other" as const,
      failure: "computer use permissions are not available on this host",
      display: {
        capability: "unavailable" as const,
        reason: "computer use permissions are not available on this host",
      },
    });
    expect(turnCapabilityAvailability("computer-use", withReason)).toEqual({
      state: "unavailable",
      reason: "computer use permissions are not available on this host",
      setup: false,
    });
    expect(
      turnCapabilityAvailability("computer-use", status({ platform: "other" as const })),
    ).toEqual({
      state: "unavailable",
      reason: "Computer use isn't available on this host.",
      setup: false,
    });
  });

  it("judges a fanout by every target and says when only some can use it", () => {
    expect(
      turnCapabilityAvailability("computer-use", {
        ...ready,
        providerDrivers: ["codex", "claudeAgent"],
      }),
    ).toEqual({ state: "available", note: null });
    expect(
      turnCapabilityAvailability("computer-use", {
        ...ready,
        providerDrivers: ["codex", "cursorCloud"],
      }),
    ).toEqual({
      state: "available",
      note: "Some selected agents can't use it and will say so.",
    });
  });

  it("warns that a thread that may run unattended needs a person's approval first", () => {
    const thread = (
      relationshipToParent: "fork" | "subagent" | null,
      launchedBy?: { kind: "launch" | "promotion" },
    ) => ({ lineage: { relationshipToParent }, launchedBy });
    expect(composerThreadMayRunUnattended("channel-worker:slack:1", undefined)).toBe(true);
    expect(composerThreadMayRunUnattended("t", thread("subagent"))).toBe(true);
    // A top-level thread another agent launched, here or from another machine.
    expect(composerThreadMayRunUnattended("t", thread(null, { kind: "launch" }))).toBe(true);
    expect(composerThreadMayRunUnattended("t", thread(null, { kind: "promotion" }))).toBe(false);
    expect(composerThreadMayRunUnattended("t", thread("fork"))).toBe(false);
    expect(
      turnCapabilityAvailability("computer-use", { ...ready, mayRunUnattended: true }),
    ).toEqual({
      state: "available",
      note: "This thread can run unattended, so a person approves computer use first.",
    });
  });
});

describe("composer app entries", () => {
  const apps = [
    { id: "com.kakao.KakaoTalkMac", name: "KakaoTalk", icon: "data:image/png;base64,AA==" },
    { id: "com.apple.finder", name: "Finder" },
    { id: "com.google.Chrome", name: "Google Chrome" },
  ];

  it("lists running apps by name on a bare @ and narrows by name, word or id", () => {
    expect(matchComposerAppItems("", ready, apps).map((item) => item.label)).toEqual([
      "Finder",
      "Google Chrome",
      "KakaoTalk",
    ]);
    expect(matchComposerAppItems("chr", ready, apps).map((item) => item.app?.id)).toEqual([
      "com.google.Chrome",
    ]);
    expect(matchComposerAppItems("com.kakao", ready, apps).map((item) => item.label)).toEqual([
      "KakaoTalk",
    ]);
    expect(matchComposerAppItems("src/", ready, apps)).toEqual([]);
    const [kakao] = matchComposerAppItems("kakao", ready, apps);
    expect(kakao).toMatchObject({ capability: "computer-use", app: apps[0] });
  });

  it("offers no apps where computer use cannot run, and caps the list", () => {
    expect(matchComposerAppItems("", { ...ready, interactionMode: "plan" }, apps)).toEqual([]);
    expect(matchComposerAppItems("", { ...ready, computerUse: null }, apps)).toEqual([]);
    const many = Array.from({ length: 50 }, (_, index) => ({
      id: `com.example.app${index}`,
      name: `App ${String(index).padStart(2, "0")}`,
    }));
    expect(matchComposerAppItems("", ready, many)).toHaveLength(COMPOSER_APP_ITEM_LIMIT);
  });

  it("shows an app whose id is too long for a chip as unavailable, saying why", () => {
    const id = "C:\\Users\\someone\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe";
    const [editor] = matchComposerAppItems("code", ready, [{ id, name: "Code" }]);
    expect(editor?.availability).toMatchObject({ state: "unavailable", setup: false });
    expect(editor && composerCapabilityDetail(editor)).toBe(
      "This app's id is too long to mention. Use @computer and name the app instead.",
    );
  });
});

describe("app chip icons", () => {
  const finder = appCapabilityContextRecord({ id: "com.apple.finder", name: "Finder" });

  it("draws an app chip with its host's icon for the app, by bundle id or by name for a path id", () => {
    expect(appChipIconResource(finder.contextId, "Finder")).toEqual({
      _tag: "native-app-icon",
      app: { _tag: "app-id", appId: "com.apple.finder" },
    });
    const notepad = appCapabilityContextRecord({
      id: "C:\\Windows\\notepad.exe",
      name: "Notepad",
    });
    expect(appChipIconResource(notepad.contextId, "Notepad")).toEqual({
      _tag: "native-app-icon",
      app: { _tag: "display-name", displayName: "Notepad" },
    });
    // @computer and @browser keep their own icons.
    expect(
      appChipIconResource(turnCapabilityContextRecord("computer-use").contextId, "Computer"),
    ).toBeNull();
  });

  it("finds each app chip in a draft or message once, and nothing in other text", () => {
    const text = [
      formatComposerContextReference(finder),
      formatComposerContextReference(turnCapabilityContextRecord("browser")),
      "then",
      formatComposerContextReference(finder),
    ].join(" ");
    expect(appChipIcons(text)).toEqual([
      {
        contextId: finder.contextId,
        resource: { _tag: "native-app-icon", app: { _tag: "app-id", appId: "com.apple.finder" } },
      },
    ]);
    expect(appChipIcons("open Finder and a window")).toEqual([]);
  });
});
