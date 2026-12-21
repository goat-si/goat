import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { V1Boundary } from "../../V1Boundary";
import ChatMarkdown from "../ChatMarkdown";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.documentElement.classList.remove("dark");
});

async function mount(content: ReactNode): Promise<HTMLElement> {
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(new FakeHost(demoWorld(), {}), {
    outbox: memoryStorage(),
    cache: null,
    demo: "test",
  });
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    box.remove();
  });
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        {content}
      </HostProvider>,
    );
  });
  await expect.poll(() => box.querySelector("[data-markdown-task-in-progress]")).not.toBeNull();
  await document.fonts.ready;
  return box;
}

const PLAN_MARKDOWN = [
  "### Execution Plan",
  "",
  "- [x] Audit streaming timeline row derivation",
  "- [~] Stabilize mid-stream Markdown blocks and cached prefix classification",
  "- [ ] Run frontend layer and ratchet checks",
].join("\n");

describe("in-progress - [~] plan checklist browser layout", () => {
  it.each(["light", "dark"] as const)(
    "aligns [~] in-progress marker with [x] and [ ] checkboxes without list bullet in %s theme",
    async (theme) => {
      document.documentElement.classList.toggle("dark", theme === "dark");
      const box = await mount(
        <V1Boundary style={{ width: 520, padding: 24 }}>
          <ChatMarkdown
            text={PLAN_MARKDOWN}
            cwd={undefined}
            environmentId={GOAT2_ENVIRONMENT_ID}
            isStreaming={false}
          />
        </V1Boundary>,
      );

      const items = [...box.querySelectorAll<HTMLLIElement>("li.task-list-item")];
      expect(items).toHaveLength(3);
      const checkedBox = items[0]?.querySelector<HTMLElement>('input[type="checkbox"]');
      const inProgressBox = items[1]?.querySelector<HTMLElement>("[data-markdown-task-in-progress]");
      const pendingBox = items[2]?.querySelector<HTMLElement>('input[type="checkbox"]');
      expect(checkedBox).not.toBeNull();
      expect(inProgressBox).not.toBeNull();
      expect(pendingBox).not.toBeNull();

      // List item marker suppressed (no double bullet)
      expect(getComputedStyle(items[1]!).listStyleType).toBe("none");
      expect(items[1]?.textContent).not.toContain("[~]");

      // Visual box size and horizontal alignment match GFM checkboxes within 2px
      const checkedRect = checkedBox!.getBoundingClientRect();
      const inProgressRect = inProgressBox!.getBoundingClientRect();
      const pendingRect = pendingBox!.getBoundingClientRect();
      expect(inProgressRect.width).toBeGreaterThanOrEqual(12);
      expect(inProgressRect.height).toBeGreaterThanOrEqual(12);
      expect(Math.abs(inProgressRect.left - checkedRect.left)).toBeLessThanOrEqual(2);
      expect(Math.abs(inProgressRect.left - pendingRect.left)).toBeLessThanOrEqual(2);
      // Distinct vertical row ordering
      expect(inProgressRect.top).toBeGreaterThan(checkedRect.top);
      expect(pendingRect.top).toBeGreaterThan(inProgressRect.top);

      // Label text column aligns with GFM [x] and [ ] items within 2px.
      const labelLeft = (li: HTMLLIElement) => {
        const range = document.createRange();
        const walker = document.createTreeWalker(li, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
          const node = walker.currentNode;
          const trimmedStart = (node.textContent ?? "").search(/\S/);
          if (trimmedStart >= 0) {
            range.setStart(node, trimmedStart);
            range.setEnd(node, trimmedStart + 1);
            return range.getBoundingClientRect().left;
          }
        }
        return -1;
      };
      const checkedLabelLeft = labelLeft(items[0]!);
      const inProgressLabelLeft = labelLeft(items[1]!);
      const pendingLabelLeft = labelLeft(items[2]!);
      expect(Math.abs(inProgressLabelLeft - checkedLabelLeft)).toBeLessThanOrEqual(2);
      expect(Math.abs(inProgressLabelLeft - pendingLabelLeft)).toBeLessThanOrEqual(2);
    },
  );
});
