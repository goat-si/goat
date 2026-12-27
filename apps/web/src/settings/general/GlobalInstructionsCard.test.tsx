// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { V1I18n } from "../../surfaces.ts";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import {
  GLOBAL_INSTRUCTIONS_L1_BUDGET,
  GlobalInstructionsCard,
} from "./GlobalInstructionsCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

async function waitForSelector<T extends Element>(
  container: HTMLElement,
  selector: string,
): Promise<T> {
  let found: T | null = null;
  await vi.waitFor(() => {
    found = container.querySelector<T>(selector);
    expect(found).not.toBeNull();
  });
  return found!;
}

function setTextareaValue(el: HTMLTextAreaElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
  setter?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

async function mountCard(again?: { readonly fake: FakeHost; readonly client: HostClient }) {
  const fake = again?.fake ?? new FakeHost(demoWorld(), {
    connect: "open",
    now: () => "2026-12-09T12:00:00.000Z",
  });
  if (!again) fake.enableMemoryScene("memory");
  const client = again?.client ?? new HostClient(fake, {
    outbox: memoryStorage(),
    cache: null,
    demo: "global-instructions-test",
  });
  const onOpenSettings = vi.fn();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <HostProvider
        value={{
          client,
          now: () => new Date("2026-12-09T12:00:00.000Z"),
          desktop: true,
          build: null,
        }}
      >
        <V1I18n>
          <GlobalInstructionsCard onOpenSettings={onOpenSettings} />
        </V1I18n>
      </HostProvider>,
    );
  });
  await waitForSelector(container, "[data-global-instructions-input]");
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, fake, client, onOpenSettings };
}

beforeEach(() => {
  setWebLocaleForTest("en");
});

afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  setWebLocaleForTest(null);
});

describe("GlobalInstructionsCard", () => {
  it("loads MEMORY.md, enforces 2,500-char L1 budget warning, and saves with allowShrink + baseRevision", async () => {
    const { container, fake } = await mountCard();
    const textarea = container.querySelector<HTMLTextAreaElement>("[data-global-instructions-input]");
    expect(textarea).not.toBeNull();
    const saveBtn = container.querySelector<HTMLButtonElement>("[data-global-instructions-save]");
    expect(saveBtn?.disabled).toBe(true);

    // Over-budget warning appears past 2,500 chars.
    await act(async () => {
      setTextareaValue(textarea!, "x".repeat(GLOBAL_INSTRUCTIONS_L1_BUDGET + 5));
    });
    expect(container.querySelector("[data-global-instructions-over-budget]")).not.toBeNull();

    // Update to concise global rule (including shrink) and save.
    const nextRule = "Execute lookups and edits directly instead of stopping at a plan.";
    await act(async () => {
      setTextareaValue(textarea!, nextRule);
    });
    expect(container.querySelector("[data-global-instructions-over-budget]")).toBeNull();
    expect(saveBtn?.disabled).toBe(false);

    await act(async () => {
      saveBtn?.click();
    });
    await waitForSelector(container, "[data-global-instructions-saved]");

    const writeFrames = fake.received.filter(
      (f): f is Extract<typeof f, { type: "memory_write_file" }> => f.type === "memory_write_file",
    );
    expect(writeFrames.length).toBeGreaterThanOrEqual(1);
    const lastWrite = writeFrames[writeFrames.length - 1];
    expect(lastWrite?.path).toBe("MEMORY.md");
    expect(lastWrite?.content).toBe(nextRule);
    expect(lastWrite?.allowShrink).toBe(true);
    expect(typeof lastWrite?.baseRevision).toBe("string");
    expect(container.querySelector("[data-global-instructions-saved]")).not.toBeNull();
  });

  it("keeps instructions in work while the page is away, until they are discarded", async () => {
    const first = await mountCard();
    const field = (container: HTMLElement) => container.querySelector<HTMLTextAreaElement>("[data-global-instructions-input]")!;
    // Read-only until the file is read.
    await vi.waitFor(() => expect(field(first.container)?.readOnly).toBe(false));
    const saved = field(first.container).value;
    await act(async () => setTextareaValue(field(first.container), "Half a rule"));
    cleanups.pop()?.();
    const second = await mountCard(first);
    expect(field(second.container).value).toBe("Half a rule");
    await act(async () => [...second.container.querySelectorAll("button")].find((b) => b.textContent === "Discard")!.click());
    cleanups.pop()?.();
    expect(field((await mountCard(first)).container).value).toBe(saved);
  });

  it("renders Korean copy when locale is ko", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const { container } = await mountCard();
    expect(container.textContent).toContain("전역 지침");
    expect(container.textContent).toContain("격리된");
  });
});
