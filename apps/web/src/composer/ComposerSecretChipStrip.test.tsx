// @vitest-environment jsdom
import { act, createRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { V1I18n } from "../i18n.tsx";
import type { SecretsStorePort } from "../settings/secrets/types.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { ComposerSecretChipStrip } from "./ComposerSecretChipStrip.tsx";
import {
  clearComposerDraft,
  composerDraftKeyForThread,
  flushComposerDraftPersistence,
  setComposerDraftText,
} from "./composerDraftStore.ts";
import { extractIsolatedSecrets } from "./composerSecretIsolation.ts";
import {
  clearIsolatedSecretsForScope,
  getIsolatedSecretChips,
  isolateSecretsInScope,
  normalizeComposerSecretScope,
} from "./composerSecretStore.ts";
import { createLargePasteChip, type LargePasteChip } from "./largePaste.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const SECRET_A = "sk-proj-99887766554433221100abcd";
const SECRET_B = "ghp_abcdefghij1234567890klmnop";

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  clearIsolatedSecretsForScope("draft:thr_strip_test");
  clearComposerDraft(composerDraftKeyForThread("thr_strip_test"));
  window.localStorage.clear();
  document.body.innerHTML = "";
});

function makeClipboardPasteEvent(plainText: string): ClipboardEvent {
  const event = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  Object.defineProperty(event, "clipboardData", {
    value: {
      getData: (type: string) => (type === "text/plain" ? plainText : ""),
      files: [],
      items: [],
      types: ["text/plain"],
    },
  });
  return event;
}

/**
 * Pastes and waits for the secret detector, which loads with the first paste that may hold a key (composerPasteDispatch.ts).
 * The browser's own paste must be stopped at once, while that detector is still loading.
 */
async function pasteAndDetect(editor: HTMLElement, plainText: string): Promise<void> {
  await act(async () => {
    const event = makeClipboardPasteEvent(plainText);
    editor.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    await vi.dynamicImportSettled();
  });
}

/** The tray that shows the chips is its own chunk, fetched when the first chip mounts it (deferredComposerSecretTray.ts). */
async function trayChunkLoaded(): Promise<void> {
  await act(async () => {
    await vi.dynamicImportSettled();
  });
}

describe("ComposerSecretChipStrip & ComposerPromptEditor isolation", () => {
  it("isolates pasted secrets (including zero-width hidden-char bypass attempts) out of persisted draft text and DOM attributes", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const draftKey = composerDraftKeyForThread("thr_strip_test");
    const editorRef = createRef<ComposerEditorHandle>();
    let latestDraft = "";

    function Harness() {
      const [val, setVal] = useState("");
      return (
        <V1I18n>
          <ComposerPromptEditor
            ref={editorRef}
            draftIdentity="thread:thr_strip_test:draft"
            value={val}
            placeholder="Write a message"
            onChange={(next) => {
              latestDraft = next;
              setVal(next);
              setComposerDraftText(draftKey, next);
            }}
            onSubmit={vi.fn()}
          />
        </V1I18n>
      );
    }

    act(() => {
      root.render(<Harness />);
    });

    const proseMirror = container.querySelector<HTMLElement>(".ProseMirror");
    expect(proseMirror).not.toBeNull();

    // Inject hidden bidi override inside sk- prefix to verify sanitizePastedText runs before secret detection.
    const obfuscatedPaste = `Deploy with sk-\u202Eproj-99887766554433221100abcd right now`;
    // Every DOM state from the paste to the finished chip, so a key that shows only while a chunk loads is caught too.
    const domStates: string[] = [];
    const observer = new MutationObserver(() => domStates.push(document.body.innerHTML));
    observer.observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true });
    await pasteAndDetect(proseMirror!, obfuscatedPaste);
    flushComposerDraftPersistence();

    // Draft text and localStorage must NEVER contain the raw secret (only the safe placeholder).
    expect(latestDraft).toBe("Deploy with [secret:API_KEY_ABCD] right now");
    expect(latestDraft).not.toContain(SECRET_A);
    const allStorageValues = Array.from({ length: window.localStorage.length }, (_, i) => {
      const k = window.localStorage.key(i);
      return k ? window.localStorage.getItem(k) ?? "" : "";
    }).join("\n");
    expect(allStorageValues).toContain("[secret:API_KEY_ABCD]");
    expect(allStorageValues).not.toContain(SECRET_A);

    // DOM text and all DOM attributes must NEVER contain the raw secret.
    expect(container.innerHTML).not.toContain(SECRET_A);
    await trayChunkLoaded();
    observer.disconnect();
    expect(container.innerHTML).not.toContain(SECRET_A);
    expect(container.textContent).toContain("sk-••••abcd");
    expect(container.querySelector("[data-composer-secret-chips='true']")).not.toBeNull();
    expect(domStates.some((html) => html.includes("[secret:API_KEY_ABCD]"))).toBe(true);
    // The part of the key after the hidden character, so the pasted form counts as well as the cleaned one.
    expect(domStates.filter((html) => html.includes("99887766554433221100abcd"))).toEqual([]);
  });

  it("isolates a key that is dragged in from another window, and leaves other drops to the editor", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };
    const changes: string[] = [];
    function Harness() {
      const [value, setValue] = useState("");
      return (
        <V1I18n>
          <ComposerPromptEditor
            draftIdentity="thread:thr_strip_test:draft"
            value={value}
            placeholder="Write a message"
            onChange={(next) => {
              changes.push(next);
              setValue(next);
            }}
            onSubmit={vi.fn()}
          />
        </V1I18n>
      );
    }
    act(() => root.render(<Harness />));
    const editor = container.querySelector<HTMLElement>(".ProseMirror")!;
    document.elementFromPoint ??= () => null;
    const drop = async (text: string) => {
      const event = new Event("drop", { bubbles: true, cancelable: true });
      Object.defineProperty(event, "dataTransfer", {
        value: { getData: (type: string) => (type === "text/plain" ? text : ""), files: [], items: [], types: ["text/plain"] },
      });
      Object.defineProperty(event, "clientX", { value: 0 });
      Object.defineProperty(event, "clientY", { value: 0 });
      await act(async () => {
        editor.dispatchEvent(event);
        await vi.dynamicImportSettled();
      });
      return event;
    };
    const event = await drop("token " + SECRET_B);
    expect(event.defaultPrevented).toBe(true);
    expect(changes.join("\n")).not.toContain(SECRET_B);
    expect(container.innerHTML).not.toContain(SECRET_B);
    expect(getIsolatedSecretChips("draft:thr_strip_test")).toHaveLength(1);
  });

  it("supports 1-click single & batch vaulting, intentional unmask, and dismiss", async () => {
    const scopeKey = normalizeComposerSecretScope("thread:thr_strip_test:draft", "i1");
    const { redactedText, extracted } = extractIsolatedSecrets({
      text: `Keys: ${SECRET_A} and ${SECRET_B}`,
    });
    isolateSecretsInScope(scopeKey, extracted);

    const created: Array<{ name: string; value: string }> = [];
    const mockStore: SecretsStorePort = {
      listSecrets: vi.fn(async () => ({ ok: true as const, secrets: [] })),
      createSecret: vi.fn(async (input) => {
        created.push({ name: input.name, value: input.value });
        return {
          ok: true as const,
          entry: {
            id: `v_${input.name}`,
            name: input.name,
            scope: input.scope,
            source: "local_vault" as const,
            createdAt: "2026-12-20T00:00:00.000Z",
          },
        };
      }),
      rotateSecret: vi.fn(async () => ({ ok: true as const })),
      revokeSecret: vi.fn(async () => ({ ok: true as const })),
    };

    let draftText = redactedText;
    const replacePlaceholder = (placeholder: string, replacement: string) => {
      draftText = draftText.replace(placeholder, replacement);
    };

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    act(() => {
      root.render(
        <V1I18n>
          <ComposerSecretChipStrip
            scopeKey={scopeKey}
            onReplacePlaceholder={replacePlaceholder}
            secretsStoreOverride={mockStore}
          />
        </V1I18n>,
      );
    });

    // Neither raw secret appears in DOM HTML or attributes.
    expect(container.innerHTML).not.toContain(SECRET_A);
    expect(container.innerHTML).not.toContain(SECRET_B);

    // Batch "Save all to Vault (2)" button is shown for >=2 isolated secrets.
    const batchButton = container.querySelector<HTMLButtonElement>("[data-secret-batch-vault='true']");
    expect(batchButton).not.toBeNull();

    await act(async () => {
      batchButton!.click();
    });

    expect(created).toEqual([
      { name: "API_KEY_ABCD", value: SECRET_A },
      { name: "GITHUB_TOKEN_MNOP", value: SECRET_B },
    ]);
    expect(draftText).toBe("Keys: vault:API_KEY_ABCD and vault:GITHUB_TOKEN_MNOP");
    expect(container.textContent).toContain("vault:API_KEY_ABCD");
    expect(container.textContent).toContain("vault:GITHUB_TOKEN_MNOP");

    // Isolate one more secret and test intentional unmask + dismiss.
    const extra = extractIsolatedSecrets({ text: `Extra ${SECRET_A}` });
    draftText = extra.redactedText;
    let extraChipId = "";
    act(() => {
      const [extraChip] = isolateSecretsInScope(scopeKey, extra.extracted);
      extraChipId = extraChip?.id ?? "";
    });
    expect(extraChipId).not.toBe("");

    // The details popover asks once more before the key becomes plain text.
    for (const step of ["manage", "paste-as-is", "insert-raw"]) {
      const button = document.querySelector<HTMLButtonElement>(`[data-secret-${step}="${extraChipId}"]`);
      expect(button).not.toBeNull();
      await act(async () => {
        button!.click();
      });
    }
    expect(draftText).toBe(`Extra ${SECRET_A}`);

    // Isolate and dismiss -> placeholder removed from draft.
    const toDismiss = extractIsolatedSecrets({ text: `Drop ${SECRET_B}` });
    draftText = toDismiss.redactedText;
    let dismissChipId = "";
    act(() => {
      const [dismissChip] = isolateSecretsInScope(scopeKey, toDismiss.extracted);
      dismissChipId = dismissChip?.id ?? "";
    });
    const dismissBtn = container.querySelector<HTMLButtonElement>(
      `[data-secret-dismiss="${dismissChipId}"]`,
    );
    act(() => {
      dismissBtn!.click();
    });
    expect(draftText).toBe("Drop ");
  });

  it("isolates secrets out of large-paste .env attachments and rewrites placeholders inside LargePasteChip on dismiss", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    let currentPastes: LargePasteChip[] = [];

    function LargePasteHarness() {
      const [val, setVal] = useState("");
      const [pastes, setPastes] = useState<ReadonlyArray<LargePasteChip>>([]);
      currentPastes = [...pastes];
      return (
        <V1I18n>
          <ComposerPromptEditor
            draftIdentity="thread:thr_strip_test:draft"
            value={val}
            placeholder="Write a message"
            largePastes={pastes}
            onChange={setVal}
            onSubmit={vi.fn()}
            onLargePaste={(text) => {
              setPastes((prev) => [...prev, createLargePasteChip(text)]);
            }}
            onRemoveLargePaste={(id) => {
              setPastes((prev) => prev.filter((item) => item.id !== id));
            }}
            onReplaceLargePaste={(id, next) => {
              setPastes((prev) => prev.map((item) => (item.id === id ? next : item)));
              return true;
            }}
          />
        </V1I18n>
      );
    }

    act(() => {
      root.render(<LargePasteHarness />);
    });

    const envLines = Array.from({ length: 28 }, (_, i) => `LINE_${i}=value_${i}`);
    envLines[5] = `OPENAI_API_KEY=${SECRET_A}`;
    const proseMirror = container.querySelector<HTMLElement>(".ProseMirror");

    await pasteAndDetect(proseMirror!, envLines.join("\n"));
    await trayChunkLoaded();

    // LargePasteChip was created WITHOUT the raw secret!
    expect(currentPastes).toHaveLength(1);
    expect(currentPastes[0]?.text).not.toContain(SECRET_A);
    expect(currentPastes[0]?.text).toContain("OPENAI_API_KEY=[secret:OPENAI_API_KEY]");

    // Dismissing the chip rewrites the LargePasteChip text so no dead [secret:...] placeholder remains.
    const chips = getIsolatedSecretChips("draft:thr_strip_test");
    expect(chips).toHaveLength(1);
    const dismissBtn = container.querySelector<HTMLButtonElement>(
      `[data-secret-dismiss="${chips[0]!.id}"]`,
    );
    expect(dismissBtn).not.toBeNull();
    act(() => {
      dismissBtn!.click();
    });
    expect(currentPastes[0]?.text).not.toContain("[secret:OPENAI_API_KEY]");
  });

  it("batch-vaults multiple secrets inside a single LargePasteChip without dropping rewrites on chip ID changes", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const vaultedCalls: Array<{ name: string; value: string }> = [];
    const fakeHostClient = {
      getSnapshot: () => ({ connection: "open", state: { cards: {} } }),
      subscribe: () => () => {},
      setDocumentHidden: () => {},
      watchHostStatus: (cb: (status: Record<string, unknown> | null) => void) => {
        cb({ secrets: true });
        return () => {};
      },
      command: vi.fn(async (body: Record<string, unknown>) => {
        const name = String(body.name ?? "");
        const value = String(body.value ?? "");
        vaultedCalls.push({ name, value });
        return {
          ok: true,
          value: {
            secret: {
              id: `v_${name}`,
              name,
              scope: String(body.scope ?? "global"),
              source: "local_vault",
              createdAt: "2026-12-20T00:00:00.000Z",
            },
          },
        };
      }),
    } as unknown as HostClient;

    let currentPastes: LargePasteChip[] = [];

    function MultiSecretLargePasteHarness() {
      const [val, setVal] = useState("");
      const [pastes, setPastes] = useState<ReadonlyArray<LargePasteChip>>([]);
      currentPastes = [...pastes];
      return (
        <HostProvider
          value={{ client: fakeHostClient, now: () => new Date(0), desktop: false, build: null }}
          offline={null}
        >
          <V1I18n>
            <ComposerPromptEditor
              draftIdentity="thread:thr_strip_test:draft"
              value={val}
              placeholder="Write a message"
              largePastes={pastes}
              onChange={setVal}
              onSubmit={vi.fn()}
              onLargePaste={(text) => {
                setPastes((prev) => [...prev, createLargePasteChip(text)]);
              }}
              onRemoveLargePaste={(id) => {
                setPastes((prev) => prev.filter((item) => item.id !== id));
              }}
              onReplaceLargePaste={(id, next) => {
                let replaced = false;
                setPastes((prev) =>
                  prev.map((item) => {
                    if (item.id === id) {
                      replaced = true;
                      return next;
                    }
                    return item;
                  }),
                );
                return replaced || currentPastes.some((item) => item.id === id);
              }}
            />
          </V1I18n>
        </HostProvider>
      );
    }

    act(() => {
      root.render(<MultiSecretLargePasteHarness />);
    });

    const envLines = Array.from({ length: 28 }, (_, i) => `LINE_${i}=value_${i}`);
    envLines[4] = `OPENAI_API_KEY=${SECRET_A}`;
    envLines[9] = `GITHUB_TOKEN=${SECRET_B}`;
    const proseMirror = container.querySelector<HTMLElement>(".ProseMirror");

    await pasteAndDetect(proseMirror!, envLines.join("\n"));
    await trayChunkLoaded();

    expect(currentPastes).toHaveLength(1);
    expect(currentPastes[0]?.text).toContain("OPENAI_API_KEY=[secret:OPENAI_API_KEY]");
    expect(currentPastes[0]?.text).toContain("GITHUB_TOKEN=[secret:GITHUB_TOKEN]");

    const batchButton = container.querySelector<HTMLButtonElement>("[data-secret-batch-vault='true']");
    expect(batchButton).not.toBeNull();

    await act(async () => {
      batchButton!.click();
    });

    await vi.waitFor(() => {
      expect(vaultedCalls).toEqual([
        { name: "OPENAI_API_KEY", value: SECRET_A },
        { name: "GITHUB_TOKEN", value: SECRET_B },
      ]);
      expect(currentPastes[0]?.text).toContain("OPENAI_API_KEY=vault:OPENAI_API_KEY");
      expect(currentPastes[0]?.text).toContain("GITHUB_TOKEN=vault:GITHUB_TOKEN");
    });
    expect(currentPastes).toHaveLength(1);
    expect(currentPastes[0]?.text).not.toContain("[secret:");
  });
});
