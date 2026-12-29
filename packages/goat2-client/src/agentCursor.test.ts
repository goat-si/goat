import { describe, expect, it } from "vitest";
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import {
  extractBrowserTabIdFromCursorTargetId,
  extractPhoneDeviceIdFromCursorTargetId,
  extractRuntimeTabId,
  isBrowserTabCursorTargetId,
  isDesktopComputerUseCursor,
  isPhoneCursorTargetId,
} from "./agentCursor.ts";

const UUID = "0f8fad5b-d9cb-469f-a165-70867728950e";
const runtime = (tab: string, epoch: string | null = "e1") => JSON.stringify(["env", "thread", epoch, tab]);
const cursor = (targetId: string, phase: string, extra: Partial<AgentCursorSnapshot> = {}) =>
  ({ identity: { targetId }, phase, ...extra }) as unknown as AgentCursorSnapshot;

describe("extractRuntimeTabId", () => {
  it("reads the tab id of a 4-tuple runtime tab id, with its popup suffix", () => {
    expect(extractRuntimeTabId(runtime(" tab-1 "))).toBe("tab-1");
    expect(extractRuntimeTabId(runtime("tab-1", null))).toBe("tab-1");
    expect(extractRuntimeTabId(`${runtime("tab-1")}:popup:2`)).toBe("tab-1:popup:2");
  });

  it("rejects anything else", () => {
    expect(extractRuntimeTabId(null)).toBeNull();
    expect(extractRuntimeTabId(undefined)).toBeNull();
    expect(extractRuntimeTabId("tab-1")).toBeNull();
    expect(extractRuntimeTabId("[not json]")).toBeNull();
    expect(extractRuntimeTabId(JSON.stringify(["env", "thread", "tab"]))).toBeNull();
    expect(extractRuntimeTabId(JSON.stringify(["", "thread", null, "tab"]))).toBeNull();
    expect(extractRuntimeTabId(JSON.stringify(["env", "thread", 3, "tab"]))).toBeNull();
    expect(extractRuntimeTabId(runtime("  "))).toBeNull();
    expect(extractRuntimeTabId(runtime("tab:popup:1"))).toBeNull();
  });
});

describe("extractBrowserTabIdFromCursorTargetId", () => {
  it("reads runtime ids, bare UUIDs and prefixed tab ids", () => {
    expect(extractBrowserTabIdFromCursorTargetId(runtime("t9"))).toBe("t9");
    expect(extractBrowserTabIdFromCursorTargetId(UUID.toUpperCase())).toBe(UUID.toUpperCase());
    expect(extractBrowserTabIdFromCursorTargetId(`${UUID}:popup:1`)).toBe(`${UUID}:popup:1`);
    expect(extractBrowserTabIdFromCursorTargetId("tab:abc")).toBe("abc");
    expect(extractBrowserTabIdFromCursorTargetId("Browser_abc")).toBe("abc");
    expect(extractBrowserTabIdFromCursorTargetId("webview-x")).toBe("x");
  });

  it("returns null for desktop targets and empty ids", () => {
    expect(extractBrowserTabIdFromCursorTargetId(null)).toBeNull();
    expect(extractBrowserTabIdFromCursorTargetId("   ")).toBeNull();
    expect(extractBrowserTabIdFromCursorTargetId("tab:")).toBeNull();
    expect(extractBrowserTabIdFromCursorTargetId("com.apple.Safari")).toBeNull();
  });
});

describe("isBrowserTabCursorTargetId", () => {
  it("recognises browser surfaces only", () => {
    for (const id of [runtime("t"), UUID, "tab", "tab:1", "tab_1", "tab-1", "browser:1", "page:1", "webview:1", " Tab:1 "]) {
      expect(isBrowserTabCursorTargetId(id)).toBe(true);
    }
    for (const id of [null, undefined, "", "  ", "com.apple.Safari", "window:12", "tabular", "page-1"]) {
      expect(isBrowserTabCursorTargetId(id)).toBe(false);
    }
  });
});

describe("isPhoneCursorTargetId", () => {
  it("recognizes phone/device surfaces and extracts device ids without matching desktop or browser targets", () => {
    for (const id of ["phone", "device", "phone:sim-1", "phone_1", "phone-1", "device:ios-1", " Phone:abc "]) {
      expect(isPhoneCursorTargetId(id)).toBe(true);
    }
    expect(extractPhoneDeviceIdFromCursorTargetId("phone:sim-1")).toBe("sim-1");
    expect(extractPhoneDeviceIdFromCursorTargetId("device:ios-9")).toBe("ios-9");
    expect(extractPhoneDeviceIdFromCursorTargetId("phone:")).toBeNull();
    expect(extractPhoneDeviceIdFromCursorTargetId("com.apple.Safari")).toBeNull();
    for (const id of [null, undefined, "", "  ", "com.apple.Safari", "window:12", "tab:1", runtime("t")]) {
      expect(isPhoneCursorTargetId(id)).toBe(false);
    }
  });
});

describe("isDesktopComputerUseCursor", () => {
  it("counts only active desktop targets and excludes both browser tabs and phones", () => {
    expect(isDesktopComputerUseCursor(null)).toBe(false);
    expect(isDesktopComputerUseCursor({ phase: "acting" })).toBe(false);
    expect(isDesktopComputerUseCursor(cursor(" ", "acting"))).toBe(false);
    expect(isDesktopComputerUseCursor(cursor("tab:1", "acting"))).toBe(false);
    expect(isDesktopComputerUseCursor(cursor("phone:sim-1", "acting"))).toBe(false);
    expect(isDesktopComputerUseCursor(cursor("device:ios-1", "moving"))).toBe(false);
    expect(isDesktopComputerUseCursor(cursor("com.apple.Finder", "hidden"))).toBe(false);
    expect(isDesktopComputerUseCursor(cursor("com.apple.Finder", "resting"))).toBe(false);
    expect(isDesktopComputerUseCursor(cursor("com.apple.Finder", "yielded"))).toBe(true);
    expect(isDesktopComputerUseCursor(cursor("com.apple.Finder", "acting"))).toBe(true);
  });
});
