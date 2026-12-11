// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as DateTime from "effect/DateTime";
import { EnvironmentId, ThreadId, TurnItemId, type Handoff } from "@goat2/contracts";
import { PROTECTED_SECRET_ARM_DELAY_MS, PROTECTED_SECRET_AUTO_HIDE_MS } from "@goat2/client";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { HandoffCard } from "./HandoffCard.tsx";
import { ProtectedSecretValue } from "../../../../components/ProtectedSecretValue.tsx";
import { SecretRequestCard, type SecretRequestTurnItem } from "./SecretRequestCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("env-protected-secret");
const THREAD_ID = ThreadId.make("thread-protected-secret");
const NOW = DateTime.makeUnsafe("2026-12-11T00:00:00.000Z");

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function mount(node: React.ReactElement): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(node);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

function makeSecretItem(patch: Partial<SecretRequestTurnItem> = {}): SecretRequestTurnItem {
  return {
    id: TurnItemId.make("sec-protected-1"),
    threadId: THREAD_ID,
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 1,
    status: "pending",
    title: null,
    startedAt: NOW,
    completedAt: null,
    updatedAt: NOW,
    type: "secret_request",
    label: "Release API token",
    reason: "Authenticate outbound deploy check.",
    secretStatus: "pending",
    ...patch,
  };
}

function makeSensitiveHandoff(patch: Partial<Handoff> = {}): Handoff {
  return {
    handoffId: "ho-device-code-1" as Handoff["handoffId"],
    kind: "device_code",
    title: "Confirm device sign-in",
    reason: "Enter the verification code in your browser.",
    state: "pending",
    requestedBy: { threadId: THREAD_ID, environmentId: ENV_ID },
    target: { environmentId: ENV_ID, path: "auth.device_code" },
    createdAt: NOW,
    updatedAt: NOW,
    ...patch,
  } as Handoff;
}

describe("4-layer protected secret & handoff UI (Web)", () => {
  it("enforces 500ms clickjacking-defense arming delay before revealing SecretRequestCard", () => {
    vi.useFakeTimers();
    const container = mount(
      <SecretRequestCard
        environmentId={ENV_ID}
        item={makeSecretItem()}
        visibility="local"
        onSubmit={vi.fn()}
      />,
    );

    const input = container.querySelector<HTMLInputElement>("input")!;
    const toggle = () => container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!;

    expect(input.type).toBe("password");
    expect(toggle().disabled).toBe(true);
    expect(toggle().getAttribute("data-protected-arming")).toBe("true");

    // Clicking before 500ms settle must not reveal.
    act(() => {
      vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
    });
    expect(toggle().disabled).toBe(true);
    act(() => {
      toggle().click();
    });
    expect(input.type).toBe("password");

    // At 500ms the reveal control arms and permits reveal.
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(toggle().disabled).toBe(false);
    expect(toggle().getAttribute("data-protected-arming")).toBeNull();

    act(() => {
      toggle().click();
    });
    expect(input.type).toBe("text");
    expect(container.querySelector('[data-protected-secret="revealed"]')).not.toBeNull();
  });

  it("auto-hides revealed secret after 60s and immediately re-masks on window blur or tab hidden", () => {
    vi.useFakeTimers();
    const container = mount(
      <SecretRequestCard
        environmentId={ENV_ID}
        item={makeSecretItem()}
        visibility="local"
        onSubmit={vi.fn()}
      />,
    );

    const input = container.querySelector<HTMLInputElement>("input")!;
    act(() => {
      vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS);
    });
    act(() => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!.click();
    });
    expect(input.type).toBe("text");
    expect(container.textContent).toContain("Hides in 60s");

    // Still revealed at 59.999s, auto-hidden at 60s.
    act(() => {
      vi.advanceTimersByTime(PROTECTED_SECRET_AUTO_HIDE_MS - 1);
    });
    expect(input.type).toBe("text");
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(input.type).toBe("password");

    // Reveal again, then blur window -> immediate re-mask AND suspended arming while blurred!
    act(() => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!.click();
    });
    expect(input.type).toBe("text");

    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(input.type).toBe("password");
    const showAfterBlur = () =>
      container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!;
    expect(showAfterBlur().disabled).toBe(true);
    expect(showAfterBlur().getAttribute("data-protected-arming")).toBe("true");

    // Staying blurred for 5s must NOT arm the button in the background.
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(showAfterBlur().disabled).toBe(true);
    expect(showAfterBlur().getAttribute("data-protected-arming")).toBe("true");

    // Returning focus starts a fresh 500ms settle (still unarmed at 499ms, armed at 500ms).
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    act(() => {
      vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
    });
    expect(showAfterBlur().disabled).toBe(true);
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(showAfterBlur().disabled).toBe(false);

    // Even when already masked, backgrounding via visibilitychange and returning requires a fresh 500ms settle.
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "hidden",
    });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(showAfterBlur().disabled).toBe(true);
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(showAfterBlur().disabled).toBe(true);
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "visible",
    });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    act(() => {
      vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
    });
    expect(showAfterBlur().disabled).toBe(true);
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(showAfterBlur().disabled).toBe(false);

    // Reveal again and trigger document visibilitychange -> hidden to verify instant re-mask.
    act(() => {
      showAfterBlur().click();
    });
    expect(input.type).toBe("text");
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "hidden",
    });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(input.type).toBe("password");
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "visible",
    });
  });

  it("tracks visibility and window focus independently (initial unfocused and mixed hide/blur return ordering)", () => {
    vi.useFakeTimers();
    const hasFocusSpy = vi.spyOn(document, "hasFocus").mockReturnValue(false);
    const container = mount(
      <SecretRequestCard
        environmentId={ENV_ID}
        item={makeSecretItem()}
        visibility="local"
        onSubmit={vi.fn()}
      />,
    );
    const toggle = () => container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!;

    // Initially unfocused: stays unarmed even after 5s.
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(toggle().disabled).toBe(true);

    // Focus arrives -> fresh 500ms settle -> arms at 500ms.
    hasFocusSpy.mockReturnValue(true);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    act(() => {
      vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
    });
    expect(toggle().disabled).toBe(true);
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(toggle().disabled).toBe(false);

    // Mixed ordering: blur AND hide, then visibility returns to "visible" while window is STILL blurred -> MUST stay unarmed!
    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(toggle().disabled).toBe(true);

    // Once window focus ALSO returns, a fresh 500ms settle starts.
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    act(() => {
      vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
    });
    expect(toggle().disabled).toBe(true);
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(toggle().disabled).toBe(false);
  });

  it("blocks copy/cut on secret inputs and never leaks secret values into DOM attributes or titles", () => {
    vi.useFakeTimers();
    const secretVal = "ghp_superSensitiveSecretToken_998877";
    const container = mount(
      <SecretRequestCard
        environmentId={ENV_ID}
        item={makeSecretItem({ label: `Token ${secretVal}` })}
        visibility="local"
        onSubmit={vi.fn()}
      />,
    );

    const input = container.querySelector<HTMLInputElement>("input")!;
    const copyEv = new Event("copy", { bubbles: true, cancelable: true });
    input.dispatchEvent(copyEv);
    expect(copyEv.defaultPrevented).toBe(true);

    const cutEv = new Event("cut", { bubbles: true, cancelable: true });
    input.dispatchEvent(cutEv);
    expect(cutEv.defaultPrevented).toBe(true);

    // No title attribute or aria-label on the input carries raw secret values.
    expect(input.getAttribute("title")).toBeNull();
  });

  it("protects sensitive token display and concealed copy in ProtectedSecretValue and HandoffCard", async () => {
    vi.useFakeTimers();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    const tokenValue = "ABCD-9921-EFGH";
    const onResolve = vi.fn().mockResolvedValue(undefined);
    const container = mount(
      <div>
        <ProtectedSecretValue value={tokenValue} label="Device code" allowCopy />
        <HandoffCard
          environmentId={ENV_ID}
          handoff={makeSensitiveHandoff()}
          inherited={false}
          onResolve={onResolve}
        />
      </div>,
    );

    // Before 500ms: secret text must NOT appear anywhere in DOM, attributes, or aria-labels; copy & reveal blocked.
    expect(container.textContent).not.toContain(tokenValue);
    expect(container.innerHTML).not.toContain(tokenValue);

    const copyBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Copy sensitive value"]')!;
    const showBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!;
    expect(copyBtn.disabled).toBe(true);
    expect(showBtn.disabled).toBe(true);

    // Sensitive handoff action button also waits 500ms before arming.
    const completeBtn = [...container.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === "Mark complete",
    )!;
    expect(completeBtn.disabled).toBe(true);

    // Advance 500ms: reveal, copy, and handoff complete all arm.
    act(() => {
      vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS);
    });
    expect(copyBtn.disabled).toBe(false);
    expect(showBtn.disabled).toBe(false);
    expect(completeBtn.disabled).toBe(false);

    // Copy sends exact value to clipboard without leaking it into button attributes.
    await act(async () => {
      copyBtn.click();
    });
    expect(writeText).toHaveBeenCalledWith(tokenValue);
    expect(copyBtn.getAttribute("aria-label")).not.toContain(tokenValue);
    expect(copyBtn.getAttribute("title")).toBeNull();

    // Reveal shows value cleanly without leaking into attributes, then auto-hides at 60s.
    act(() => {
      showBtn.click();
    });
    expect(container.textContent).toContain(tokenValue);
    const valueEl = container.querySelector<HTMLElement>('[data-protected-secret-value="true"]')!;
    expect(valueEl.getAttribute("aria-label")).not.toContain(tokenValue);
    expect(valueEl.getAttribute("title")).toBeNull();

    act(() => {
      vi.advanceTimersByTime(PROTECTED_SECRET_AUTO_HIDE_MS);
    });
    expect(container.textContent).not.toContain(tokenValue);
  });
});
