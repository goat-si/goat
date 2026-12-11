// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { V1I18n } from "../../i18n";
import { SETTINGS_SECRETS_PATH } from "../SettingsMode";
import { SettingsNav } from "../SettingsNav";
import { getSecretsCopy } from "./copy";
import { SecretCreatePanel } from "./SecretCreatePanel";
import { SecretRowCard } from "./SecretRowCard";
import type { SecretEntry, SecretsMutationResult } from "./types";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
  document.body.innerHTML = "";
});

function mountNode(node: React.ReactNode) {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(<V1I18n>{node}</V1I18n>);
  });
  return container;
}

function makeEscape(opts: { isComposing?: boolean; keyCode?: number } = {}) {
  const event = new KeyboardEvent("keydown", {
    key: "Escape",
    bubbles: true,
    cancelable: true,
    isComposing: opts.isComposing ?? false,
  });
  if (opts.keyCode !== undefined) {
    Object.defineProperty(event, "keyCode", { value: opts.keyCode, configurable: true });
  }
  return event;
}

const SAMPLE_ENTRY: SecretEntry = {
  id: "sec-1",
  name: "OPENAI_API_KEY",
  scope: "global",
  domain: "api.openai.com",
  description: "Test key",
  source: "local_vault",
  createdAt: "2026-12-01T00:00:00.000Z",
  rotatedAt: null,
};

describe("SecretCreatePanel & SecretRowCard Escape close with buffer scrub (PR-036)", () => {
  it("closes SecretCreatePanel on real Escape while scrubbing the password buffer, ignoring IME Escape and in-flight submits", async () => {
    const copy = getSecretsCopy("en");
    const onCancel = vi.fn();
    let resolveSubmit: ((value: SecretsMutationResult<SecretEntry>) => void) | null = null;
    const onSubmit = vi.fn(
      () =>
        new Promise<SecretsMutationResult<SecretEntry>>((resolve) => {
          resolveSubmit = resolve;
        }),
    );

    const host = mountNode(
      <SecretCreatePanel copy={copy} onSubmit={onSubmit} onCancel={onCancel} />,
    );
    const secretInput = host.querySelector<HTMLInputElement>("[data-secret-input]")!;
    expect(secretInput).not.toBeNull();
    secretInput.value = "sk-top-secret-value";
    secretInput.focus();

    // IME Escape must not close or scrub.
    act(() => {
      secretInput.dispatchEvent(makeEscape({ isComposing: true }));
      secretInput.dispatchEvent(makeEscape({ isComposing: false, keyCode: 229 }));
    });
    expect(onCancel).not.toHaveBeenCalled();
    expect(secretInput.value).toBe("sk-top-secret-value");

    // Real Escape scrubs buffer, consumes Escape, and calls onCancel.
    const realEsc = makeEscape();
    act(() => {
      secretInput.dispatchEvent(realEsc);
    });
    expect(realEsc.defaultPrevented).toBe(true);
    expect(secretInput.value).toBe("");
    expect(onCancel).toHaveBeenCalledTimes(1);

    // While submit is in flight, Escape does not cancel.
    const nameInput = host.querySelector<HTMLInputElement>('input[name="secretName"]')!;
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(nameInput, "MY_API_KEY");
      nameInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    secretInput.value = "sk-inflight";
    const form = host.querySelector("form")!;
    act(() => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    expect(onSubmit).toHaveBeenCalledTimes(1);

    act(() => {
      form.dispatchEvent(makeEscape());
    });
    expect(onCancel).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveSubmit?.({ ok: true, entry: SAMPLE_ENTRY });
      await Promise.resolve();
    });
  });

  it("closes SecretRowCard rotate and revoke inline panels on real Escape with buffer scrub and focus restoration", async () => {
    const copy = getSecretsCopy("en");
    let resolveRotate: ((value: SecretsMutationResult<SecretEntry>) => void) | null = null;
    const onRotate = vi.fn(
      () =>
        new Promise<SecretsMutationResult<SecretEntry>>((resolve) => {
          resolveRotate = resolve;
        }),
    );
    const onRevoke = vi.fn(async () => ({ ok: true as const }));

    const host = mountNode(
      <SecretRowCard
        entry={SAMPLE_ENTRY}
        locale="en"
        copy={copy}
        onRotate={onRotate}
        onRevoke={onRevoke}
      />,
    );
    const buttons = Array.from(host.querySelectorAll<HTMLButtonElement>("button"));
    const rotateTrigger = buttons.find((b) => b.textContent === copy.rotateButton)!;
    const revokeTrigger = buttons.find((b) => b.textContent === copy.revokeButton)!;

    // 1. Rotate inline form: IME Escape ignored; real Escape scrubs buffer, closes form, restores focus.
    act(() => rotateTrigger.click());
    const rotateInput = host.querySelector<HTMLInputElement>(`[data-secret-rotate-input="${SAMPLE_ENTRY.id}"]`)!;
    expect(rotateInput).not.toBeNull();
    rotateInput.value = "sk-rotated-secret";
    rotateInput.focus();

    act(() => {
      rotateInput.dispatchEvent(makeEscape({ isComposing: true }));
      rotateInput.dispatchEvent(makeEscape({ isComposing: false, keyCode: 229 }));
    });
    expect(host.querySelector(`[data-secret-rotate-input="${SAMPLE_ENTRY.id}"]`)).not.toBeNull();
    expect(rotateInput.value).toBe("sk-rotated-secret");

    const escRotate = makeEscape();
    act(() => {
      rotateInput.dispatchEvent(escRotate);
    });
    expect(escRotate.defaultPrevented).toBe(true);
    expect(rotateInput.value).toBe("");
    expect(host.querySelector(`[data-secret-rotate-input="${SAMPLE_ENTRY.id}"]`)).toBeNull();
    expect(document.activeElement).toBe(rotateTrigger);

    // 2. While rotate is pending, Escape does not close the rotate panel.
    act(() => rotateTrigger.click());
    const pendingInput = host.querySelector<HTMLInputElement>(`[data-secret-rotate-input="${SAMPLE_ENTRY.id}"]`)!;
    pendingInput.value = "sk-pending-rotate";
    const rotateForm = host.querySelector("form")!;
    act(() => {
      rotateForm.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    expect(onRotate).toHaveBeenCalledTimes(1);
    act(() => {
      rotateForm.dispatchEvent(makeEscape());
    });
    expect(host.querySelector(`[data-secret-rotate-input="${SAMPLE_ENTRY.id}"]`)).not.toBeNull();
    await act(async () => {
      resolveRotate?.({ ok: true, entry: SAMPLE_ENTRY });
      await Promise.resolve();
    });

    // 3. Revoke confirmation region: IME Escape ignored; real Escape closes region and restores focus.
    act(() => revokeTrigger.click());
    const revokeRegion = host.querySelector<HTMLElement>('[role="alertdialog"]')!;
    expect(revokeRegion).not.toBeNull();
    const confirmBtn = revokeRegion.querySelector<HTMLButtonElement>("button")!;
    confirmBtn.focus();

    act(() => {
      confirmBtn.dispatchEvent(makeEscape({ isComposing: true }));
      confirmBtn.dispatchEvent(makeEscape({ isComposing: false, keyCode: 229 }));
    });
    expect(host.querySelector('[role="alertdialog"]')).not.toBeNull();

    const escRevoke = makeEscape();
    act(() => {
      confirmBtn.dispatchEvent(escRevoke);
    });
    expect(escRevoke.defaultPrevented).toBe(true);
    expect(host.querySelector('[role="alertdialog"]')).toBeNull();
    expect(document.activeElement).toBe(revokeTrigger);
  });

  it("closes inline secret panels instead of navigating out of SettingsNav when Escape is pressed on buttons, inputs, or while pending", async () => {
    const copy = getSecretsCopy("en");
    const onReturn = vi.fn();
    let resolveRevoke: ((value: SecretsMutationResult) => void) | null = null;
    const onRevoke = vi.fn(
      () =>
        new Promise<SecretsMutationResult>((resolve) => {
          resolveRevoke = resolve;
        }),
    );

    function SettingsSecretsHarness() {
      const [creating, setCreating] = useState(true);
      return (
        <div>
          <SettingsNav
            path={SETTINGS_SECRETS_PATH}
            onOpen={() => {}}
            returnControl={{ label: "Back", onReturn }}
          />
          {creating ? (
            <SecretCreatePanel
              copy={copy}
              onSubmit={async () => ({ ok: true, entry: SAMPLE_ENTRY })}
              onCancel={() => setCreating(false)}
            />
          ) : null}
          <SecretRowCard
            entry={SAMPLE_ENTRY}
            locale="en"
            copy={copy}
            onRotate={async () => ({ ok: true, entry: SAMPLE_ENTRY })}
            onRevoke={onRevoke}
          />
        </div>
      );
    }

    const host = mountNode(<SettingsSecretsHarness />);

    // 1. Escape on a non-editable button inside SecretCreatePanel closes the panel & scrubs buffer without calling SettingsNav onReturn.
    const secretInput = host.querySelector<HTMLInputElement>("[data-secret-input]")!;
    secretInput.value = "sk-settings-nav-test";
    const cancelCreateBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("section button")).find(
      (btn) => btn.textContent === copy.cancelButton,
    )!;
    cancelCreateBtn.focus();
    act(() => {
      cancelCreateBtn.dispatchEvent(makeEscape());
    });
    expect(secretInput.value).toBe("");
    expect(host.querySelector("[data-secret-input]")).toBeNull();
    expect(onReturn).not.toHaveBeenCalled();

    // 2. Escape on a button inside SecretRowCard's rotate form closes & scrubs without calling SettingsNav onReturn.
    const rowButtons = Array.from(host.querySelectorAll<HTMLButtonElement>("article button"));
    const rotateTrigger = rowButtons.find((b) => b.textContent === copy.rotateButton)!;
    const revokeTrigger = rowButtons.find((b) => b.textContent === copy.revokeButton)!;

    act(() => rotateTrigger.click());
    const rotateInput = host.querySelector<HTMLInputElement>(`[data-secret-rotate-input="${SAMPLE_ENTRY.id}"]`)!;
    rotateInput.value = "sk-rotate-btn-test";
    const cancelRotateBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("form button")).find(
      (btn) => btn.textContent === copy.cancelButton,
    )!;
    cancelRotateBtn.focus();
    act(() => {
      cancelRotateBtn.dispatchEvent(makeEscape());
    });
    expect(rotateInput.value).toBe("");
    expect(host.querySelector(`[data-secret-rotate-input="${SAMPLE_ENTRY.id}"]`)).toBeNull();
    expect(document.activeElement).toBe(rotateTrigger);
    expect(onReturn).not.toHaveBeenCalled();

    // 3. Escape on a button inside Revoke confirm while pending keeps confirmation open AND blocks SettingsNav onReturn.
    act(() => revokeTrigger.click());
    const confirmRevokeBtn = host.querySelector<HTMLButtonElement>('[role="alertdialog"] button')!;
    act(() => confirmRevokeBtn.click());
    expect(onRevoke).toHaveBeenCalledTimes(1);
    confirmRevokeBtn.focus();
    act(() => {
      confirmRevokeBtn.dispatchEvent(makeEscape());
    });
    expect(host.querySelector('[role="alertdialog"]')).not.toBeNull();
    expect(onReturn).not.toHaveBeenCalled();

    await act(async () => {
      resolveRevoke?.({ ok: true });
      await Promise.resolve();
    });

    // Dismiss revoke panel via Escape on its button, then verify bare Escape now returns from Settings normally.
    act(() => {
      confirmRevokeBtn.dispatchEvent(makeEscape());
    });
    expect(host.querySelector('[role="alertdialog"]')).toBeNull();
    expect(onReturn).not.toHaveBeenCalled();

    act(() => {
      document.body.dispatchEvent(makeEscape());
    });
    expect(onReturn).toHaveBeenCalledTimes(1);
  });
});
