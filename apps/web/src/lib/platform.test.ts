import { describe, expect, it } from "vitest";
import { normalizePlatform, resolveHostOs, syncDocumentPlatformAttribute } from "./platform.ts";

function fakeDocument(initial?: Record<string, string>): {
  readonly doc: Document;
  readonly attrs: Map<string, string>;
} {
  const attrs = new Map<string, string>(Object.entries(initial ?? {}));
  const documentElement = {
    getAttribute: (name: string) => attrs.get(name) ?? null,
    setAttribute: (name: string, value: string) => {
      attrs.set(name, value);
    },
    removeAttribute: (name: string) => {
      attrs.delete(name);
    },
  };
  return {
    doc: { documentElement } as unknown as Document,
    attrs,
  };
}

describe("lib/platform", () => {
  it("normalizes Electron, UA Client Hints, and navigator.platform vocabularies", () => {
    expect(normalizePlatform("darwin")).toBe("darwin");
    expect(normalizePlatform("MacIntel")).toBe("darwin");
    expect(normalizePlatform("macOS")).toBe("darwin");
    expect(normalizePlatform("iPhone")).toBe("darwin");

    expect(normalizePlatform("win32")).toBe("win32");
    expect(normalizePlatform("Win32")).toBe("win32");
    expect(normalizePlatform("Windows")).toBe("win32");
    expect(normalizePlatform("win64")).toBe("win32");

    expect(normalizePlatform("linux")).toBe("linux");
    expect(normalizePlatform("Linux x86_64")).toBe("linux");
    expect(normalizePlatform("X11")).toBe("linux");

    expect(normalizePlatform("web")).toBeNull();
    expect(normalizePlatform("")).toBeNull();
    expect(normalizePlatform(null)).toBeNull();
    expect(normalizePlatform(undefined)).toBeNull();
  });

  it("resolves host OS with deterministic precedence (explicit -> data-platform -> desktop -> uaData -> navigator -> linux)", () => {
    const winDoc = fakeDocument({ "data-platform": "win32" });
    expect(resolveHostOs({ document: winDoc.doc, navigatorPlatform: "MacIntel" })).toBe("win32");

    const webDoc = fakeDocument({ "data-platform": "web" });
    expect(resolveHostOs({ document: webDoc.doc, userAgentDataPlatform: "macOS", navigatorPlatform: "Linux x86_64" })).toBe("darwin");
    expect(resolveHostOs({ document: webDoc.doc, userAgentDataPlatform: null, navigatorPlatform: "Win32" })).toBe("win32");
    expect(resolveHostOs({ document: webDoc.doc, userAgentDataPlatform: null, navigatorPlatform: "" })).toBe("linux");

    expect(resolveHostOs({ platform: "darwin", document: winDoc.doc })).toBe("darwin");
    expect(resolveHostOs({ desktopPlatform: "linux", document: webDoc.doc, navigatorPlatform: "MacIntel" })).toBe("linux");

    // Explicit platform: "web" ignores desktop data-platform and falls through to navigator.
    expect(resolveHostOs({ platform: "web", document: winDoc.doc, userAgentDataPlatform: "macOS" })).toBe("darwin");
    expect(resolveHostOs({ platform: "web", document: winDoc.doc, navigatorPlatform: "Linux x86_64" })).toBe("linux");
    // Explicit navigatorPlatform without userAgentDataPlatform is not shadowed by host browser UA hints.
    expect(resolveHostOs({ document: null, navigatorPlatform: "Win32" })).toBe("win32");
  });

  it("syncs data-platform and data-desktop-client deterministically and is SSR-safe", () => {
    expect(syncDocumentPlatformAttribute(null, { desktopPlatform: "win32" })).toBe("win32");
    expect(syncDocumentPlatformAttribute(null, { desktopPlatform: null })).toBe("web");

    const { doc, attrs } = fakeDocument();
    expect(syncDocumentPlatformAttribute(doc, { desktopPlatform: "darwin" })).toBe("darwin");
    expect(attrs.get("data-platform")).toBe("darwin");
    expect(attrs.has("data-desktop-client")).toBe(true);

    expect(syncDocumentPlatformAttribute(doc, { desktopPlatform: "win32" })).toBe("win32");
    expect(attrs.get("data-platform")).toBe("win32");
    expect(attrs.has("data-desktop-client")).toBe(true);

    expect(syncDocumentPlatformAttribute(doc, { desktopPlatform: "linux" })).toBe("linux");
    expect(attrs.get("data-platform")).toBe("linux");
    expect(attrs.has("data-desktop-client")).toBe(true);

    expect(syncDocumentPlatformAttribute(doc, { desktopPlatform: null })).toBe("web");
    expect(attrs.get("data-platform")).toBe("web");
    expect(attrs.has("data-desktop-client")).toBe(false);

    // Automatic boot sync without env preserves a pre-stamped valid data-platform when no bridge is present.
    attrs.set("data-platform", "linux");
    expect(syncDocumentPlatformAttribute(doc)).toBe("linux");
    expect(attrs.get("data-platform")).toBe("linux");
  });
});
