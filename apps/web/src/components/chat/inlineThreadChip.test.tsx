// @vitest-environment jsdom
// Verifies ChatMarkdown thread: link sanitization and rendering.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { EnvironmentId } from "@goat2/contracts";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { Transport } from "../../host/transport.ts";
import ChatMarkdown from "../ChatMarkdown.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const mounted: Array<{ root: Root; host: HTMLDivElement }> = [];

afterEach(() => {
  while (mounted.length > 0) {
    const item = mounted.pop()!;
    act(() => item.root.unmount());
    item.host.remove();
  }
});

function mount(node: React.ReactElement): HTMLDivElement {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  mounted.push({ root, host });
  act(() => root.render(node));
  return host;
}

describe("ChatMarkdown thread: link sanitization", () => {
  it("renders valid thread: links through the full ChatMarkdown sanitizer pipeline as clickable unified pills and strips invalid ones", () => {
    const transport: Transport = {
      state: "open",
      send() {},
      close() {},
      onState: () => () => {},
      onFrame: () => () => {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    try {
      const host = mount(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <ChatMarkdown
            text={[
              "Follow up in [Thread: Fix flaky auth redirect test](thread:t-auth) and [Remote check](thread:studio-node:t-remote).",
              "",
              "Invalid: [empty](thread:) and [colon](thread::bad) and [raw](<a href=\"thread:has space\">bad</a>).",
            ].join("\n")}
            cwd={undefined}
            environmentId={EnvironmentId.make("goat2-local")}
          />
        </HostProvider>,
      );

      const localChip = host.querySelector<HTMLButtonElement>('[data-markdown-thread-link="t-auth"]');
      expect(localChip).not.toBeNull();
      expect(localChip?.getAttribute("data-slot")).toBe("context-chip");
      expect(localChip?.getAttribute("data-context-chip-appearance")).toBe("pill");
      expect(localChip?.querySelector("svg")).not.toBeNull();
      expect(localChip?.querySelector('[data-slot="context-chip-label"]')?.textContent).toBe(
        "Fix flaky auth redirect test",
      );

      const remoteChip = host.querySelector<HTMLButtonElement>(
        '[data-markdown-thread-link="t-remote"][data-markdown-thread-host="studio-node"]',
      );
      expect(remoteChip).not.toBeNull();
      expect(remoteChip?.getAttribute("data-slot")).toBe("context-chip");
      expect(remoteChip?.getAttribute("data-context-chip-appearance")).toBe("pill");
      expect(remoteChip?.querySelector("svg")).not.toBeNull();
      expect(remoteChip?.querySelector('[data-slot="context-chip-label"]')?.textContent).toBe("Remote check");

      const anchors = [...host.querySelectorAll<HTMLAnchorElement>("a")];
      for (const anchor of anchors) {
        const href = anchor.getAttribute("href") ?? "";
        expect(href.toLowerCase()).not.toContain("thread:");
      }
    } finally {
      client.close();
    }
  });
});
