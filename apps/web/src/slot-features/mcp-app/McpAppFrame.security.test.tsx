// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY } from "@goat2/client";
import { mcpAppAllowAttribute } from "@goat2/client/mcp-app";
import {
  completeConfirmDialogClose,
  readConfirmDialogState,
  resetConfirmDialogForTests,
  respondToConfirmDialog,
  subscribeConfirmDialogHost,
} from "../../confirmDialog.ts";
import { McpAppFrame } from "./McpAppFrame.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const originalUserActivationDesc = Object.getOwnPropertyDescriptor(Navigator.prototype, "userActivation")
  ?? Object.getOwnPropertyDescriptor(window.navigator, "userActivation");

function setUserActivation(isActive: boolean) {
  Object.defineProperty(window.navigator, "userActivation", {
    configurable: true,
    value: { isActive, hasBeenActive: isActive },
  });
}

beforeEach(() => {
  resetConfirmDialogForTests();
  setUserActivation(true);
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  resetConfirmDialogForTests();
  if (originalUserActivationDesc) {
    Object.defineProperty(window.navigator, "userActivation", originalUserActivationDesc);
  } else {
    Object.defineProperty(window.navigator, "userActivation", { configurable: true, value: undefined });
  }
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("P1-7 + P2-9: McpAppFrame ui/open-link consent, strict allow policy, and props.html CSP+lockdown", () => {
  it("mcpAppAllowAttribute defaults to full deny-all baseline and grants only declared permissions", () => {
    const defaultAllow = mcpAppAllowAttribute(undefined);
    expect(defaultAllow).toBe(ARTIFACT_IFRAME_PERMISSIONS_POLICY);
    expect(defaultAllow).toContain("camera 'none'");
    expect(defaultAllow).toContain("microphone 'none'");
    expect(defaultAllow).toContain("geolocation 'none'");
    expect(defaultAllow).toContain("clipboard-write 'none'");
    expect(defaultAllow).toContain("usb 'none'");

    const cameraOnly = mcpAppAllowAttribute({ camera: {} });
    expect(cameraOnly).toContain("camera");
    expect(cameraOnly).not.toContain("camera 'none'");
    expect(cameraOnly).toContain("microphone 'none'");
    expect(cameraOnly).toContain("geolocation 'none'");
    expect(cameraOnly).toContain("usb 'none'");
  });

  it("enforces CSP + egress lockdown on offline props.html and preserves declared connectDomains via CSP only", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    // Offline props.html (no connectDomains/frameDomains): CSP meta BEFORE lockdown script + strict allow attr
    act(() => {
      root.render(createElement(McpAppFrame, { title: "Inline App", html: "<!doctype html><p>Hello</p>" }));
    });
    const iframe = host.querySelector<HTMLIFrameElement>("iframe")!;
    const srcDoc = iframe.getAttribute("srcdoc") ?? "";
    expect(iframe.getAttribute("allow")).toBe(ARTIFACT_IFRAME_PERMISSIONS_POLICY);
    expect(srcDoc).toContain('http-equiv="Content-Security-Policy"');
    expect(srcDoc).toContain("__goatSandboxEgressLocked");
    expect(srcDoc.indexOf("Content-Security-Policy")).toBeLessThan(srcDoc.indexOf("__goatSandboxEgressLocked"));

    // Declared connectDomains: CSP allows declared domain and does NOT inject offline-only egress lockdown
    act(() => {
      root.render(
        createElement(McpAppFrame, {
          title: "Connected App",
          html: "<!doctype html><p>Weather</p>",
          app: {
            attachmentId: "att-1",
            server: "weather",
            tool: "forecast",
            resourceUri: "ui://weather/forecast",
            csp: { connectDomains: ["https://api.weather.test"] },
          },
        }),
      );
    });
    const connectedIframe = host.querySelector<HTMLIFrameElement>("iframe")!;
    const connectedDoc = connectedIframe.getAttribute("srcdoc") ?? "";
    expect(connectedDoc).toContain("connect-src https://api.weather.test");
    expect(connectedDoc).not.toContain("__goatSandboxEgressLocked");
  });

  it("ui/open-link blocks same-origin/credentials and requires explicit user consent with initialFocus:'cancel'", async () => {
    const windowOpen = vi.spyOn(window, "open").mockReturnValue(null);
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    act(() => {
      root.render(createElement(McpAppFrame, { title: "Link App", src: "https://app.example.com/view" }));
    });
    const iframe = host.querySelector<HTMLIFrameElement>("iframe")!;
    iframe.tabIndex = 0;
    iframe.focus();

    const replies: Array<{ message: unknown }> = [];
    const fakeWin = {
      postMessage: (message: unknown) => replies.push({ message }),
    } as unknown as Window;
    Object.defineProperty(iframe, "contentWindow", { configurable: true, value: fakeWin });

    const send = async (id: number, url: string) => {
      await act(async () => {
        window.dispatchEvent(
          new MessageEvent("message", {
            data: { jsonrpc: "2.0", id, method: "ui/open-link", params: { url } },
            origin: "https://app.example.com",
            source: fakeWin,
          }),
        );
        await Promise.resolve();
        await Promise.resolve();
      });
    };

    // 1. Same-origin & embedded credentials rejected upfront (-32602)
    await send(1, `${window.location.origin}/settings`);
    expect(replies.at(-1)?.message).toMatchObject({ id: 1, error: { code: -32602 } });
    await send(2, "https://user:pass@example.com/a");
    expect(replies.at(-1)?.message).toMatchObject({ id: 2, error: { code: -32602 } });
    expect(windowOpen).not.toHaveBeenCalled();

    // 2. Valid external URL without mounted ConfirmDialogHost -> fails closed (-32000)
    await send(3, "https://example.com/no-host");
    expect(replies.at(-1)?.message).toMatchObject({ id: 3, error: { code: -32000 } });
    expect(windowOpen).not.toHaveBeenCalled();

    // 3. With ConfirmDialogHost: decline -> -32000; approve -> opens & responds {}
    const seen: Array<{ message: string; initialFocus?: string | undefined }> = [];
    const decisions = [false, true];
    const unsub = subscribeConfirmDialogHost(() => {
      const s = readConfirmDialogState();
      if (s.status === "confirming") {
        seen.push({ message: s.message, initialFocus: s.initialFocus });
        respondToConfirmDialog(decisions.shift() ?? false);
        completeConfirmDialogClose();
      }
    });
    try {
      await send(4, "https://example.com/declined");
      expect(seen).toHaveLength(1);
      expect(seen[0]?.initialFocus).toBe("cancel");
      expect(seen[0]?.message).toContain("https://example.com/declined");
      expect(replies.at(-1)?.message).toMatchObject({ id: 4, error: { code: -32000 } });
      expect(windowOpen).not.toHaveBeenCalled();

      await send(5, "https://example.com/approved");
      expect(seen).toHaveLength(2);
      expect(windowOpen).toHaveBeenCalledWith("https://example.com/approved", "_blank", "noopener,noreferrer");
      expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 5, result: {} });
    } finally {
      unsub();
    }
  });

  it("ui/open-link on desktop reaches the openExternal bridge only after approval and never window.open", async () => {
    const windowOpen = vi.spyOn(window, "open").mockReturnValue(null);
    const openExternal = vi.fn(async (_url: string) => true);
    const desktopWindow = window as { goat2Desktop?: unknown };
    const previousDesktop = desktopWindow.goat2Desktop;
    desktopWindow.goat2Desktop = { openExternal };
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
      if (previousDesktop === undefined) delete desktopWindow.goat2Desktop;
      else desktopWindow.goat2Desktop = previousDesktop;
    };

    act(() => {
      root.render(createElement(McpAppFrame, { title: "Link App", src: "https://app.example.com/view" }));
    });
    const iframe = host.querySelector<HTMLIFrameElement>("iframe")!;
    iframe.tabIndex = 0;
    iframe.focus();
    const replies: unknown[] = [];
    const fakeWin = { postMessage: (message: unknown) => replies.push(message) } as unknown as Window;
    Object.defineProperty(iframe, "contentWindow", { configurable: true, value: fakeWin });

    const callsWhileAsking: number[] = [];
    const decisions = [false, true, true, true];
    const unsub = subscribeConfirmDialogHost(() => {
      if (readConfirmDialogState().status !== "confirming") return;
      callsWhileAsking.push(openExternal.mock.calls.length);
      respondToConfirmDialog(decisions.shift() ?? false);
      completeConfirmDialogClose();
    });
    const send = async (id: number, url: string) => {
      await act(async () => {
        window.dispatchEvent(
          new MessageEvent("message", {
            data: { jsonrpc: "2.0", id, method: "ui/open-link", params: { url } },
            origin: "https://app.example.com",
            source: fakeWin,
          }),
        );
        await Promise.resolve();
        await Promise.resolve();
      });
    };
    try {
      await send(1, "https://example.com/declined");
      expect(replies.at(-1)).toMatchObject({ id: 1, error: { code: -32000 } });
      expect(openExternal).not.toHaveBeenCalled();

      await send(2, "https://example.com/approved");
      expect(callsWhileAsking).toEqual([0, 0]);
      expect(openExternal.mock.calls).toEqual([["https://example.com/approved"]]);
      expect(replies.at(-1)).toEqual({ jsonrpc: "2.0", id: 2, result: {} });

      // The bridge refuses the link, or its IPC call fails: the app must not be told the link opened.
      openExternal.mockResolvedValueOnce(false);
      await send(3, "https://example.com/refused");
      expect(replies.at(-1)).toMatchObject({ id: 3, error: { code: -32000 } });
      openExternal.mockRejectedValueOnce(new Error("ipc closed"));
      await send(4, "https://example.com/ipc-error");
      expect(replies.at(-1)).toMatchObject({ id: 4, error: { code: -32000 } });

      // While one approved link is still opening, another request is refused without asking.
      let settle: (opened: boolean) => void = () => undefined;
      openExternal.mockReturnValueOnce(new Promise<boolean>((resolve) => { settle = resolve; }));
      decisions.push(true, true);
      await send(5, "https://example.com/slow");
      const asked = callsWhileAsking.length;
      await send(6, "https://example.com/second");
      expect(replies.at(-1)).toMatchObject({ id: 6, error: { code: -32000 } });
      expect(callsWhileAsking).toHaveLength(asked);
      await act(async () => settle(true));
      expect(replies.at(-1)).toEqual({ jsonrpc: "2.0", id: 5, result: {} });
      expect(windowOpen).not.toHaveBeenCalled();
    } finally {
      unsub();
    }
  });
});
