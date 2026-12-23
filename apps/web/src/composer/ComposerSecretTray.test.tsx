// @vitest-environment jsdom
// The composer's secret surfaces around the chips: details popover, Add secret dialog, sent-key warning and card fill.
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { V1I18n } from "../i18n.tsx";
import {
  registerVisibleSecretCard,
  secretRequestDraftKey,
  secretRequestDrafts,
} from "../dock/secretRequestDraftStore.ts";
import { extractIsolatedSecrets } from "./composerSecretIsolation.ts";
import {
  clearIsolatedSecretsForScope,
  dropVaultedSecretsForDraft,
  getIsolatedSecretChips,
  isolateSecretsInScope,
  keepSecretsOfEdit,
  moveNewThreadSecrets,
  readIsolatedSecret,
} from "./composerSecretStore.ts";
import { ComposerSecretTray } from "./ComposerSecretTray.tsx";
import {
  closeAddSecretDialog,
  dismissSentSecretNotice,
  noteSentSecrets,
  openAddSecretDialog,
} from "./composerSecretUi.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "thr_tray_test";
const SCOPE = "draft:" + THREAD;
const KEY = "ghp_abcdefghij1234567890klmnop";
const NEWER_KEY = "ghp_zyxwvutsrq0987654321ponmlk";

let cleanup: (() => void) | null = null;
let draft = "";

afterEach(() => {
  cleanup?.();
  cleanup = null;
  draft = "";
  act(() => {
    closeAddSecretDialog();
    for (const scope of [SCOPE, "draft:new"]) {
      clearIsolatedSecretsForScope(scope);
      dismissSentSecretNotice(scope);
    }
  });
  document.body.innerHTML = "";
});

function mountTray(initial = "") {
  draft = initial;
  function Harness() {
    const [value, setValue] = useState(initial);
    const update = (next: string) => {
      draft = next;
      setValue(next);
    };
    return (
      <V1I18n>
        <p>{value.length}</p>
        <ComposerSecretTray
          scopeKey={SCOPE}
          disabled={false}
          onReplacePlaceholder={(from, to) => update(draft.split(from).join(to))}
          onInsertText={(text) => update(draft + text)}
        />
      </V1I18n>
    );
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  act(() => root.render(<Harness />));
}

/** The dialog's code loads the first time it opens. */
async function openDialog() {
  act(() => openAddSecretDialog(SCOPE));
  await act(() => vi.dynamicImportSettled());
}

function paste(text: string) {
  const result = extractIsolatedSecrets({
    text,
    existingNames: new Set(getIsolatedSecretChips(SCOPE).map((chip) => chip.suggestedName)),
  });
  isolateSecretsInScope(SCOPE, result.extracted);
  return result.redactedText;
}

function query<T extends HTMLElement>(selector: string): T {
  const element = document.querySelector<T>(selector);
  if (!element) throw new Error("not on screen: " + selector);
  return element;
}

async function click(selector: string) {
  await act(async () => {
    query(selector).click();
    await Promise.resolve();
  });
}

function type(input: HTMLInputElement, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function submit(form: HTMLFormElement | null) {
  await act(async () => {
    form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
}

describe("pasted key details", () => {
  it("puts the key in the message only after a second confirmation", async () => {
    mountTray(paste("token " + KEY));
    const id = getIsolatedSecretChips(SCOPE)[0]!.id;
    await click('[data-secret-manage="' + id + '"]');
    expect(document.body.innerHTML).not.toContain(KEY);

    await click('[data-secret-paste-as-is="' + id + '"]');
    expect(draft).not.toContain(KEY);
    await click('[data-secret-insert-raw="' + id + '"]');

    expect(draft).toBe("token " + KEY);
    expect(getIsolatedSecretChips(SCOPE)).toHaveLength(0);
    expect(readIsolatedSecret(id)).toBeUndefined();
  });

  it("renames the key in the message too and refuses a name that is itself a key", async () => {
    mountTray(paste("GITHUB_TOKEN=" + KEY));
    const id = getIsolatedSecretChips(SCOPE)[0]!.id;
    await click('[data-secret-manage="' + id + '"]');
    const input = query<HTMLInputElement>('[data-secret-popover="' + id + '"] input');

    type(input, NEWER_KEY);
    await submit(input.form);
    expect(document.querySelector('[role="alert"]')).not.toBeNull();
    expect(draft).toBe("GITHUB_TOKEN=[secret:GITHUB_TOKEN]");

    type(input, "DEPLOY_TOKEN");
    await submit(input.form);
    expect(draft).toBe("GITHUB_TOKEN=[secret:DEPLOY_TOKEN]");
  });

  it("replaces the older key that had the same name", async () => {
    const first = paste("GITHUB_TOKEN=" + KEY);
    const second = paste("GITHUB_TOKEN=" + NEWER_KEY);
    mountTray(first + " " + second);
    const [older, newer] = getIsolatedSecretChips(SCOPE);
    await click('[data-secret-manage="' + newer!.id + '"]');
    await click('[data-secret-replace="' + newer!.id + '"]');

    expect(readIsolatedSecret(newer!.id)).toBeUndefined();
    const left = getIsolatedSecretChips(SCOPE);
    expect(left.map((chip) => chip.suggestedName)).toEqual(["GITHUB_TOKEN"]);
    expect(readIsolatedSecret(older!.id)).toBe(NEWER_KEY);
    expect(draft).toBe("GITHUB_TOKEN=[secret:GITHUB_TOKEN] GITHUB_TOKEN=[secret:GITHUB_TOKEN]");
  });
});

describe("filling the card on screen", () => {
  const key = secretRequestDraftKey(THREAD, "req_1");

  it("writes the key into the card's draft and moves focus there, without submitting", async () => {
    const form = document.body.appendChild(document.createElement("form"));
    form.id = "card-form";
    const field = form.appendChild(document.createElement("input"));
    const unregister = registerVisibleSecretCard({ threadId: THREAD, requestKey: key, formId: "card-form" });
    try {
      mountTray(paste(KEY));
      const id = getIsolatedSecretChips(SCOPE)[0]!.id;
      await click('[data-secret-manage="' + id + '"]');
      await click('[data-secret-fill-card="' + id + '"]');
      expect(secretRequestDrafts.read(key).secret).toBe(KEY);
      expect(document.activeElement).toBe(field);
      expect(getIsolatedSecretChips(SCOPE)).toHaveLength(1);
    } finally {
      act(() => {
        unregister();
        secretRequestDrafts.clear(key);
      });
    }
  });

  it("offers nothing when two cards could take the key, or the card belongs to another thread", async () => {
    const cards = [
      registerVisibleSecretCard({ threadId: THREAD, requestKey: "a", formId: "none" }),
      registerVisibleSecretCard({ threadId: THREAD, requestKey: "b", formId: "none" }),
    ];
    mountTray(paste(KEY));
    const id = getIsolatedSecretChips(SCOPE)[0]!.id;
    await click('[data-secret-manage="' + id + '"]');
    expect(document.querySelector("[data-secret-fill-card]")).toBeNull();
    act(() => {
      for (const unregister of cards) unregister();
    });
    let unregisterOther = () => {};
    act(() => {
      unregisterOther = registerVisibleSecretCard({ threadId: "thr_other", requestKey: "c", formId: "none" });
    });
    expect(document.querySelector("[data-secret-fill-card]")).toBeNull();
    act(() => unregisterOther());
  });
});

describe("Add secret dialog", () => {
  it("reads NAME=value from one paste and puts only the name in the message", async () => {
    mountTray("Use ");
    await openDialog();
    const [value, name] = document.querySelectorAll<HTMLInputElement>("[data-add-secret-dialog] input");
    expect(value!.type).toBe("password");
    type(value!, "STRIPE_KEY=plain-value-1234");
    expect(name!.value).toBe("STRIPE_KEY");
    await submit(value!.form);

    expect(draft).toBe("Use [secret:STRIPE_KEY] ");
    const chip = getIsolatedSecretChips(SCOPE)[0]!;
    expect(JSON.stringify(chip)).not.toContain("plain-value-1234");
    expect(readIsolatedSecret(chip.id)).toBe("plain-value-1234");
    expect(document.querySelector("[data-add-secret-dialog]")).toBeNull();
  });

  it("keeps a 1Password reference as a reference, with no save to vault action", async () => {
    mountTray();
    await openDialog();
    const [value, name] = document.querySelectorAll<HTMLInputElement>("[data-add-secret-dialog] input");
    type(value!, "op://Work/Deploy/token");
    type(name!, "DEPLOY_TOKEN");
    await submit(value!.form);
    const chip = getIsolatedSecretChips(SCOPE)[0]!;
    expect(readIsolatedSecret(chip.id)).toBe("op://Work/Deploy/token");
    expect(document.querySelector("[data-secret-save-vault]")).toBeNull();
  });

  it("keeps a Base64 secret whole and leaves the name to the person", async () => {
    mountTray();
    await openDialog();
    const [value, name] = document.querySelectorAll<HTMLInputElement>("[data-add-secret-dialog] input");
    type(value!, "QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
    expect(name!.value).toBe("");
    expect(document.body.innerHTML).not.toContain("QWxhZGRp");
    type(name!, "BASIC_AUTH");
    await submit(value!.form);
    expect(draft).toBe("[secret:BASIC_AUTH] ");
    expect(readIsolatedSecret(getIsolatedSecretChips(SCOPE)[0]!.id)).toBe("QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
  });

  it("opens only in the composer it was asked from", () => {
    mountTray();
    act(() => openAddSecretDialog("draft:thr_other"));
    expect(document.querySelector("[data-add-secret-dialog]")).toBeNull();
  });
});

describe("a key found in a sent message", () => {
  it("warns that it must be replaced, names the provider and never shows the key", async () => {
    mountTray();
    await act(async () => noteSentSecrets(THREAD, "here it is " + KEY));
    const notice = query('[data-sent-secret-notice="true"]');
    expect(notice.textContent).toContain("GitHub");
    expect(document.body.innerHTML).not.toContain(KEY);
    act(() => notice.querySelector("button")!.click());
    expect(document.querySelector("[data-sent-secret-notice]")).toBeNull();
  });

  it("warns for the same keys that a paste isolates", async () => {
    for (const [text, label] of [
      ["glpat-abcdefghij1234567890", "GitLab"],
      ["-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n-----END PRIVATE KEY-----", ""],
    ] as const) {
      mountTray();
      await act(async () => noteSentSecrets(THREAD, text));
      expect(query('[data-sent-secret-notice="true"]').textContent).toContain(label);
      cleanup?.();
      act(() => dismissSentSecretNotice(SCOPE));
    }
  });

  it("says nothing for ordinary text or a placeholder", async () => {
    mountTray();
    await act(async () => noteSentSecrets(THREAD, "use [secret:GITHUB_TOKEN] please"));
    expect(document.querySelector("[data-sent-secret-notice]")).toBeNull();
  });

  it("follows a new thread to the thread its first message created, with its undecided keys", async () => {
    isolateSecretsInScope("draft:new", extractIsolatedSecrets({ text: KEY }).extracted);
    mountTray();
    dropVaultedSecretsForDraft(null);
    act(() => moveNewThreadSecrets(THREAD));
    // The scan ends after the keys moved. The send names the created thread, so the warning still finds it.
    await act(async () => noteSentSecrets(THREAD, "here " + KEY));
    expect(document.querySelector("[data-sent-secret-notice]")).not.toBeNull();
    expect(getIsolatedSecretChips(SCOPE)).toHaveLength(1);
    expect(getIsolatedSecretChips("draft:new")).toHaveLength(0);
  });
});

describe("an edited queued message", () => {
  it("leaves its keys with the thread, because the saved text holds only their names", () => {
    isolateSecretsInScope("edit:thread:" + THREAD + ":q_1", extractIsolatedSecrets({ text: KEY }).extracted);
    keepSecretsOfEdit("edit:thread:" + THREAD + ":q_1");
    expect(getIsolatedSecretChips(SCOPE)).toHaveLength(1);
    isolateSecretsInScope("edit:bot:b1:x", extractIsolatedSecrets({ text: NEWER_KEY }).extracted);
    keepSecretsOfEdit("edit:bot:b1:x");
    expect(getIsolatedSecretChips("edit:bot:b1:x")).toEqual([]);
  });
});
