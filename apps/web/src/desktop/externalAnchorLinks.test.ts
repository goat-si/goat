// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { installDesktopExternalAnchorLinks } from "./externalAnchorLinks.ts";
import { openUrl } from "../providers/providerInstance.ts";
import { openRemoteEditorUrl } from "../remoteOpen.ts";

function makeEventHost() {
  const listeners = new Map<string, Set<EventListener>>();
  const doc: Pick<Document, "addEventListener" | "removeEventListener"> = {
    addEventListener(type: string, listener: EventListenerOrEventListenerObject) {
      const fn = typeof listener === "function" ? listener : listener.handleEvent.bind(listener);
      let set = listeners.get(type);
      if (!set) {
        set = new Set();
        listeners.set(type, set);
      }
      set.add(fn);
    },
    removeEventListener(type: string, listener: EventListenerOrEventListenerObject) {
      const fn = typeof listener === "function" ? listener : listener.handleEvent.bind(listener);
      listeners.get(type)?.delete(fn);
    },
  };
  const dispatch = (
    type: "click" | "auxclick",
    target: EventTarget,
    options: {
      readonly isTrusted?: boolean;
      readonly defaultPrevented?: boolean;
      readonly button?: number;
      readonly metaKey?: boolean;
      readonly ctrlKey?: boolean;
      readonly shiftKey?: boolean;
    } = {},
  ) => {
    const event = {
      type,
      target,
      isTrusted: options.isTrusted ?? true,
      defaultPrevented: options.defaultPrevented ?? false,
      button: options.button ?? (type === "auxclick" ? 1 : 0),
      metaKey: options.metaKey ?? false,
      ctrlKey: options.ctrlKey ?? false,
      shiftKey: options.shiftKey ?? false,
      preventDefault() {
        this.defaultPrevented = true;
      },
    };
    for (const listener of listeners.get(type) ?? []) {
      listener(event as unknown as Event);
    }
    return event;
  };
  return { doc, dispatch };
}

describe("installDesktopExternalAnchorLinks (P2-8)", () => {
  afterEach(() => {
    document.body.innerHTML = "";
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    vi.restoreAllMocks();
  });

  it("routes trusted _blank anchor clicks and external middle-clicks through goat2Desktop.openExternal", () => {
    const openExternal = vi.fn(async () => true);
    const { doc, dispatch } = makeEventHost();
    const cleanup = installDesktopExternalAnchorLinks(doc, {
      location: { origin: "http://localhost:5733" },
      goat2Desktop: { openExternal },
    });
    try {
      const link = document.createElement("a");
      link.href = "https://github.com/goat-si/goat";
      link.target = "_blank";
      const span = document.createElement("span");
      link.appendChild(span);
      document.body.appendChild(link);

      const click = dispatch("click", span, { button: 0 });
      expect(click.defaultPrevented).toBe(true);
      expect(openExternal).toHaveBeenCalledWith("https://github.com/goat-si/goat");

      // Modified click (Cmd/Ctrl+click) on a non-_blank external link also routes over IPC.
      const plainExt = document.createElement("a");
      plainExt.href = "https://example.com/docs";
      document.body.appendChild(plainExt);
      const modClick = dispatch("click", plainExt, { button: 0, metaKey: true });
      expect(modClick.defaultPrevented).toBe(true);
      expect(openExternal).toHaveBeenCalledWith("https://example.com/docs");

      // Middle-click on an external link routes over IPC.
      const aux = dispatch("auxclick", plainExt, { button: 1 });
      expect(aux.defaultPrevented).toBe(true);
      expect(openExternal).toHaveBeenCalledTimes(3);
    } finally {
      cleanup();
    }
  });

  it("skips untrusted events, already-handled clicks, download links, unsafe schemes, and internal same-origin links", () => {
    const openExternal = vi.fn(async () => true);
    const { doc, dispatch } = makeEventHost();
    const cleanup = installDesktopExternalAnchorLinks(doc, {
      location: { origin: "http://localhost:5733" },
      goat2Desktop: { openExternal },
    });
    try {
      const link = document.createElement("a");
      link.href = "https://example.com/ok";
      link.target = "_blank";
      document.body.appendChild(link);

      // Untrusted synthetic click is ignored.
      dispatch("click", link, { isTrusted: false });
      expect(openExternal).not.toHaveBeenCalled();

      // Already-handled click (defaultPrevented) is not double-opened.
      dispatch("click", link, { defaultPrevented: true });
      expect(openExternal).not.toHaveBeenCalled();

      // Download links are skipped.
      const dl = document.createElement("a");
      dl.href = "https://example.com/file.zip";
      dl.target = "_blank";
      dl.setAttribute("download", "file.zip");
      document.body.appendChild(dl);
      dispatch("click", dl);
      expect(openExternal).not.toHaveBeenCalled();

      // Unsafe javascript: scheme is ignored.
      const jsLink = document.createElement("a");
      jsLink.setAttribute("href", "javascript:alert(1)");
      jsLink.target = "_blank";
      document.body.appendChild(jsLink);
      dispatch("click", jsLink);
      expect(openExternal).not.toHaveBeenCalled();

      // Same-origin non-_blank internal link middle-click or modified click is skipped.
      const internal = document.createElement("a");
      internal.href = "http://localhost:5733/settings/general";
      document.body.appendChild(internal);
      dispatch("auxclick", internal, { button: 1 });
      dispatch("click", internal, { button: 0, metaKey: true });
      expect(openExternal).not.toHaveBeenCalled();
    } finally {
      cleanup();
    }
  });

  it("routes providerInstance.openUrl and remoteOpen.openRemoteEditorUrl over goat2Desktop.openExternal when present", async () => {
    const openExternal = vi.fn(async () => true);
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { openExternal };

    openUrl("https://auth.example.com/login");
    expect(openExternal).toHaveBeenCalledWith("https://auth.example.com/login");
    expect(windowOpen).not.toHaveBeenCalled();

    const opened = await openRemoteEditorUrl("https://vscode.dev/github/goat-si/goat");
    expect(opened).toBe(true);
    expect(openExternal).toHaveBeenCalledWith("https://vscode.dev/github/goat-si/goat");
    expect(windowOpen).not.toHaveBeenCalled();
  });
});
