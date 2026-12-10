import { describe, expect, it } from "vitest";
import { computerUseObservedTarget, computerUseRunStatus, computerUseCatalogApp, computerUseAppName, computerUseAppToolIcon, computerUseObservedApp } from "./computerUse.ts";

describe("computerUseObservedTarget", () => {
  it("names the app and window an observation reported", () => {
    expect(
      computerUseObservedTarget({
        content: [],
        structuredContent: { app_name: "Finder", window_title: "Downloads" },
      }),
    ).toBe("Downloads in Finder");
    expect(computerUseObservedTarget({ app_name: "Finder" })).toBe("Finder");
    expect(computerUseObservedTarget([{ type: "text", text: "x" }])).toBeNull();
    // GOAT moves the structured fields into JSON text beside a screenshot (#1154).
    const folded = JSON.stringify({ app_name: "Finder", window_title: "Downloads" });
    expect(
      computerUseObservedTarget([
        { type: "text", text: folded },
        { type: "image", mimeType: "image/png", data: "AAAA" },
      ]),
    ).toBe("Downloads in Finder");
    expect(
      computerUseObservedTarget({ content: [{ type: "text", text: "{not json" }] }),
    ).toBeNull();
  });

  it("names a window once when its title is only the app's name", () => {
    expect(computerUseObservedTarget({ app_name: "KakaoTalk", window_title: "KakaoTalk" })).toBe(
      "KakaoTalk",
    );
    expect(
      computerUseObservedTarget({ app_name: "Calculator", window_title: " calculator " }),
    ).toBe("Calculator");
  });
});

describe("computerUseRunStatus", () => {
  it("maps tool lifecycle to the card's status", () => {
    expect(computerUseRunStatus("inProgress")).toBe("running");
    expect(computerUseRunStatus("completed")).toBe("succeeded");
    expect(computerUseRunStatus("failed")).toBe("failed");
    expect(computerUseRunStatus("declined")).toBe("denied");
    expect(computerUseRunStatus("stopped")).toBe("stopped");
    expect(computerUseRunStatus(undefined)).toBeNull();
  });
});

describe("computer use app icons", () => {
  const catalog = [
    { id: "com.apple.finder", name: "Finder", icon: "data:image/png;base64,AA==" },
    { id: "com.apple.Safari", name: "Safari" },
  ];

  it("finds a call's app by bundle id, then by name, and never by a pid alone", () => {
    expect(computerUseCatalogApp({ bundleId: "COM.APPLE.FINDER" }, catalog)?.name).toBe("Finder");
    expect(computerUseCatalogApp({ name: "safari", pid: 42 }, catalog)?.id).toBe(
      "com.apple.Safari",
    );
    expect(computerUseCatalogApp({ pid: 42 }, catalog)).toBe(null);
    expect(computerUseCatalogApp({ bundleId: "com.example.gone" }, catalog)).toBe(null);
    expect(computerUseCatalogApp(null, catalog)).toBe(null);
  });

  it("reads the app an observation names, from structured content or folded JSON text", () => {
    expect(
      computerUseObservedApp({
        structuredContent: { app_name: "Finder", bundle_id: "com.apple.finder" },
      }),
    ).toEqual({ bundleId: "com.apple.finder", name: "Finder" });
    expect(
      computerUseObservedApp({ content: [{ type: "text", text: '{"app_name":"Safari"}' }] }),
    ).toEqual({ name: "Safari" });
    expect(computerUseObservedApp({ content: [{ type: "text", text: "done" }] })).toBe(null);
  });
});

describe("computerUseAppToolIcon", () => {
  it("names the app by bundle id first, then by name, and leaves a pid-only call generic", () => {
    expect(
      computerUseAppToolIcon({ name: "Finder", pid: 4 }, { bundleId: "com.apple.finder" }),
    ).toEqual({
      _tag: "native-app",
      app: { _tag: "app-id", appId: "com.apple.finder" },
    });
    expect(computerUseAppToolIcon({ pid: 4 }, { name: "Safari" })).toEqual({
      _tag: "native-app",
      app: { _tag: "display-name", displayName: "Safari" },
    });
    expect(computerUseAppToolIcon({ pid: 4 }, null)).toBeUndefined();
    // An executable path is not an app id or a display name the icon asset can look up.
    expect(
      computerUseAppToolIcon({ bundleId: "C:\\Apps\\a.exe", name: "/usr/bin/gedit" }),
    ).toBeUndefined();
  });

  it("gives the accessible label the app's name, else its id", () => {
    expect(computerUseAppName({ pid: 4 }, { name: "Finder", bundleId: "com.apple.finder" })).toBe(
      "Finder",
    );
    expect(computerUseAppName({ bundleId: "com.apple.finder" })).toBe("com.apple.finder");
    expect(computerUseAppName({ pid: 4 }, null)).toBeNull();
  });
});
