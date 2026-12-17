// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MemoryEffectivePromptPreview } from "../../host/memory.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import {
  MemoryEffectivePromptDrawer,
  type MemoryEffectivePromptDrawerBot,
} from "./MemoryEffectivePromptDrawer.tsx";
import { containsForbiddenJargon } from "./memoryViewModel.ts";

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

const SAMPLE_BOTS: readonly MemoryEffectivePromptDrawerBot[] = [
  { botId: "ops-bot", name: "Ops Bot", excludeSharedMemory: true },
  { botId: "helper-bot", name: "Helper Bot", excludeSharedMemory: false },
];

const SAMPLE_PREVIEW: MemoryEffectivePromptPreview = {
  botId: "ops-bot",
  excludeSharedMemory: true,
  l1Hash: "9a3f1c8d2e7b",
  slots: [
    {
      slot: "user",
      path: "USER.md",
      charsUsed: 0,
      charsBudget: 2000,
      truncatedChars: 0,
      included: false,
      reason: "Excluded by bot shared memory isolation",
    },
    {
      slot: "global_rules",
      path: "MEMORY.md",
      charsUsed: 2500,
      charsBudget: 2500,
      truncatedChars: 320,
      included: true,
    },
    {
      slot: "bot",
      path: "bots/ops-bot/MEMORY.md",
      charsUsed: 640,
      charsBudget: 2000,
      truncatedChars: 0,
      included: true,
    },
    {
      slot: "taxonomy",
      path: "TAXONOMY.md",
      charsUsed: 0,
      charsBudget: 0,
      truncatedChars: 0,
      included: false,
      reason: "Filing guide only; never injected on normal turns.",
    },
  ],
  rendered:
    '<goat_memory l1_hash="9a3f1c8d2e7b" scope="bot:ops-bot">\n## Bot Memory\n- Run canary checks.\n</goat_memory>',
};

function mountDrawer(options: {
  readonly open?: boolean;
  readonly loading?: boolean;
  readonly error?: string | null;
  readonly preview?: MemoryEffectivePromptPreview | null;
  readonly selectedBotId?: string | null;
}) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const onSelectBot = vi.fn();
  const onClose = vi.fn();

  act(() => {
    root.render(
      <MemoryEffectivePromptDrawer
        open={options.open ?? true}
        loading={options.loading ?? false}
        error={options.error ?? null}
        preview={options.preview === undefined ? SAMPLE_PREVIEW : options.preview}
        selectedBotId={options.selectedBotId === undefined ? "ops-bot" : options.selectedBotId}
        bots={SAMPLE_BOTS}
        onSelectBot={onSelectBot}
        onClose={onClose}
      />,
    );
  });

  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });

  return { container, onSelectBot, onClose };
}

describe("MemoryEffectivePromptDrawer", () => {
  it("maps live host reason codes to plain language", () => {
    const { container } = mountDrawer({
      preview: {
        ...SAMPLE_PREVIEW,
        slots: [
          { slot: "user", path: "USER.md", charsUsed: 0, charsBudget: 2000, truncatedChars: 0, included: false, reason: "excluded_shared_memory" },
          { slot: "global_rules", path: "MEMORY.md", charsUsed: 0, charsBudget: 2500, truncatedChars: 0, included: false, reason: "read_error" },
        ],
      },
    });
    expect(container.textContent).toContain("Excluded by bot shared memory isolation");
    expect(container.textContent).toContain("Could not read this file");
    expect(container.textContent).not.toContain("excluded_shared_memory");
    expect(container.textContent).not.toContain("read_error");
  });

  it("localizes the local estimate label", () => {
    setWebLocaleForTest("ko");
    const { container } = mountDrawer({ preview: { ...SAMPLE_PREVIEW, l1Hash: "" } });
    expect(container.querySelector("[data-memory-prompt-estimate]")?.textContent).toBe("로컬 추정치");
  });
  it("renders slot budgets, TAXONOMY.md excluded badge, truncation warning, isolation badge, and raw block toggle", () => {
    const { container, onSelectBot, onClose } = mountDrawer({});

    const dialog = container.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog).not.toBeNull();
    // Raw L1 hash and file paths stay collapsed behind Show metadata by default; bot name stays visible on the bot slot.
    expect(container.querySelector("[data-memory-prompt-hash]")).toBeNull();
    expect(container.querySelector('[data-memory-prompt-slot="bot"]')?.textContent).toContain("Ops Bot");
    const metaToggle = container.querySelector<HTMLButtonElement>("[data-memory-prompt-meta-toggle]");
    expect(metaToggle?.getAttribute("aria-expanded")).toBe("false");
    act(() => {
      metaToggle?.click();
    });
    expect(metaToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelector("[data-memory-prompt-hash]")?.textContent).toBe("9a3f1c8d2e7b");
    expect(container.querySelector('[data-memory-slot-path="bot"]')?.textContent).toBe("bots/ops-bot/MEMORY.md");
    act(() => {
      metaToggle?.click();
    });
    expect(metaToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("[data-memory-prompt-hash]")).toBeNull();
    expect(container.querySelector("[data-memory-prompt-isolated-badge]")?.textContent).toContain(
      "Shared memory excluded",
    );

    // Slot char budgets
    expect(container.querySelector('[data-memory-slot-usage="bot"]')?.textContent).toBe(
      "640 / 2000 chars",
    );
    expect(container.querySelector('[data-memory-slot-usage="global_rules"]')?.textContent).toBe(
      "2500 / 2500 chars",
    );

    // Truncation warning
    expect(container.querySelector('[data-memory-slot-truncated="global_rules"]')?.textContent).toContain(
      "This preview omits 320 characters. The agent can read the full file.",
    );

    // TAXONOMY.md excluded badge + filing guide reason
    expect(container.querySelector('[data-memory-slot-excluded="taxonomy"]')?.textContent).toBe(
      "Excluded",
    );
    expect(container.querySelector('[data-memory-prompt-slot="taxonomy"]')?.textContent).toContain(
      "Filing guide only; never injected on normal turns.",
    );

    // Bot selector change
    const select = container.querySelector<HTMLSelectElement>("[data-memory-prompt-bot-select]");
    expect(select).not.toBeNull();
    act(() => {
      if (select) {
        select.value = "";
        select.dispatchEvent(new Event("change", { bubbles: true }));
      }
    });
    expect(onSelectBot).toHaveBeenCalledWith(null);

    act(() => {
      if (select) {
        select.value = "helper-bot";
        select.dispatchEvent(new Event("change", { bubbles: true }));
      }
    });
    expect(onSelectBot).toHaveBeenCalledWith("helper-bot");

    // Raw block toggle
    expect(container.querySelector("[data-memory-prompt-raw]")).toBeNull();
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-memory-prompt-raw-toggle]")?.click();
    });
    const rawPre = container.querySelector<HTMLElement>("[data-memory-prompt-raw]");
    expect(rawPre).not.toBeNull();
    expect(rawPre?.textContent).toContain("<goat_memory");
    expect(rawPre?.textContent).toContain("Run canary checks.");

    // Escape closes drawer
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);

    // Zero forbidden jargon and zero em-dashes
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
    expect(container.textContent).not.toContain("—");
  });

  it("returns null when closed and closes on backdrop click when open", () => {
    const closed = mountDrawer({ open: false });
    expect(closed.container.querySelector("[data-memory-prompt-drawer]")).toBeNull();

    const opened = mountDrawer({ open: true });
    act(() => {
      opened.container.querySelector<HTMLElement>("[data-memory-prompt-drawer-backdrop]")?.click();
    });
    expect(opened.onClose).toHaveBeenCalledTimes(1);
  });

  it("never renders a previous bot's preview while loading or failing for another selected bot", () => {
    // Delayed response: preview still belongs to ops-bot while selectedBotId switched to helper-bot.
    const loadingView = mountDrawer({
      selectedBotId: "helper-bot",
      loading: true,
      preview: SAMPLE_PREVIEW,
    });
    expect(loadingView.container.querySelector("[data-memory-prompt-loading]")).not.toBeNull();
    expect(loadingView.container.querySelector("[data-memory-prompt-slots]")).toBeNull();
    expect(loadingView.container.querySelector("[data-memory-prompt-isolated-badge]")).toBeNull();

    // Failed fetch: preview still belongs to ops-bot while helper-bot failed to load.
    const errorView = mountDrawer({
      selectedBotId: "helper-bot",
      loading: false,
      error: "Could not load helper-bot memory",
      preview: SAMPLE_PREVIEW,
    });
    expect(errorView.container.querySelector('[role="alert"]')?.textContent).toContain("Could not load helper-bot memory");
    expect(errorView.container.querySelector("[data-memory-prompt-slots]")).toBeNull();
    expect(errorView.container.querySelector("[data-memory-prompt-isolated-badge]")).toBeNull();
  });
});
