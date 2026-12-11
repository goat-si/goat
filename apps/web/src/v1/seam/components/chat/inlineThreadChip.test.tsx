// @vitest-environment jsdom
// Verifies INLINE-THREAD-REF-01: MarkdownThreadLink (standard & conversation links) and
// ComposerThreadNodeView share one unified <ContextChip kind="thread"> pill with MessagesSquareIcon.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { NodeViewProps } from "@tiptap/react";
import { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { Transport } from "../../../../host/transport.ts";
import ChatMarkdown from "../../../components/ChatMarkdown.tsx";
import { MarkdownThreadLink } from "./MarkdownThreadLink.tsx";
import { ComposerThreadNodeView } from "../../goat2/composer/composerChipNodes.tsx";

vi.mock("@tiptap/react", () => ({
  NodeViewWrapper: ({
    children,
    as: _as,
    contentEditable: _contentEditable,
    ...rest
  }: {
    children?: React.ReactNode;
    as?: string;
    contentEditable?: boolean;
  } & Record<string, unknown>) => createElement("span", rest, children),
  ReactNodeViewRenderer: () => () => null,
}));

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

describe("INLINE-THREAD-REF-01 unified inline thread reference chips", () => {
  it("renders standard MarkdownThreadLink via unified pill ContextChip with MessagesSquareIcon", () => {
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
          <MarkdownThreadLink
            environmentId={EnvironmentId.make("goat2-local")}
            threadId={ThreadId.make("t-auth")}
            label="Thread: Fix flaky auth redirect test"
            markdown="[Thread: Fix flaky auth redirect test](thread:t-auth)"
          />
        </HostProvider>,
      );
      const chip = host.querySelector<HTMLButtonElement>('[data-markdown-thread-link="t-auth"]');
      expect(chip).not.toBeNull();
      expect(chip?.getAttribute("data-slot")).toBe("context-chip");
      expect(chip?.getAttribute("data-context-chip-appearance")).toBe("pill");
      expect(chip?.getAttribute("title")).toBeNull();
      expect(chip?.querySelector("svg")).not.toBeNull();
      expect(chip?.querySelector('[data-slot="context-chip-label"]')?.textContent).toBe(
        "Fix flaky auth redirect test",
      );
    } finally {
      client.close();
    }
  });

  it("renders conversation MarkdownThreadLink via unified pill ContextChip with MessagesSquareIcon", () => {
    const uuid = "b0575585-1111-4222-8333-444455556666";
    const host = mount(
      <MarkdownThreadLink
        environmentId={EnvironmentId.make("goat2-local")}
        threadId={ThreadId.make(`conversation://${uuid}`)}
        label="Worker review"
        markdown={`[Worker review](conversation://${uuid})`}
      />,
    );
    const chip = host.querySelector<HTMLButtonElement>(`[data-markdown-conversation-link="${uuid}"]`);
    expect(chip).not.toBeNull();
    expect(chip?.getAttribute("data-slot")).toBe("context-chip");
    expect(chip?.getAttribute("data-context-chip-appearance")).toBe("pill");
    expect(chip?.getAttribute("title")).toBeNull();
    expect(chip?.querySelector("svg")).not.toBeNull();
    expect(chip?.querySelector('[data-slot="context-chip-label"]')?.textContent).toBe("Worker review");
  });

  it("renders ComposerThreadNodeView via the exact same pill ContextChip, showing remote machine and selection ring", () => {
    const props = {
      node: {
        attrs: {
          threadId: "t-auth",
          host: "studio-node",
          machineName: "Mac Studio",
          title: "Fix flaky auth redirect test",
          source: "mention",
        },
      },
      selected: true,
    } as unknown as NodeViewProps;
    const host = mount(<ComposerThreadNodeView {...props} />);
    const chip = host.querySelector<HTMLElement>('[data-composer-thread-chip="true"]');
    expect(chip).not.toBeNull();
    expect(chip?.getAttribute("data-slot")).toBe("context-chip");
    expect(chip?.getAttribute("data-context-chip-appearance")).toBe("pill");
    expect(chip?.getAttribute("title")).toBeNull();
    expect(chip?.className).toContain("ring-1");
    expect(chip?.querySelector("svg")).not.toBeNull();
    expect(chip?.querySelector('[data-slot="context-chip-label"]')?.textContent).toBe(
      "Fix flaky auth redirect test",
    );
    expect(chip?.querySelector("[data-composer-thread-machine]")?.textContent).toContain("Mac Studio");
  });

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
