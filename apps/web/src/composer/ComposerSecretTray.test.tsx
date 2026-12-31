// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio covers composerSendCheck.ts, the bar and its actions through the real editor, under other file names
// A key on its way into a message, through the real editor: it waits in the bar until the person decides.
import { act, createRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { registerVisibleSecretCard, secretRequestDraftKey, secretRequestDrafts } from "../dock/secretRequestDraftStore.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "@goat2/client";
import { V1I18n } from "../i18n.tsx";
import { CloudThreadComposer } from "../cloud-agents/CloudThreadComposer.tsx";
import type { OpenCloudThread } from "../cloud-agents/useCloudThread.ts";
import { UserMessageInlineEditor } from "../timeline/UserMessageInlineEditor.tsx";
import { sendUnlessHeld } from "./composerSendCheck.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { clearComposerDraft, composerDraftKeyForThread, flushComposerDraftPersistence, getComposerDraft, setComposerDraft } from "./composerDraftStore.ts";
import { readDraftChips } from "./composerDraftChips.ts";
import type { SecretDestination } from "./composerSecretScope.ts";
import { withoutExpiredSecrets } from "./composerSecretRef.ts";
import { closeAddSecretDialog, dismissSentSecretNotice, noteSentSecrets } from "./composerSecretUi.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "thr_tray_test";
const DRAFT = composerDraftKeyForThread(THREAD);
const KEY = "ghp_abcdefghij1234567890klmnop";
const OTHER_KEY = "sk-proj-99887766554433221100abcd";
const HELD = "secret-ref:0123456789abcdef0123456789abcdef";

let cleanup: (() => void) | null = null;
afterEach(() => {
  act(() => {
    closeAddSecretDialog();
    dismissSentSecretNotice("draft:" + THREAD);
  });
  cleanup?.();
  cleanup = null;
  clearComposerDraft(DRAFT);
  window.localStorage.clear();
  document.body.innerHTML = "";
});

type Answer = { ok: boolean; value?: unknown; error?: { reason: string; message: string } };

function mount(options: { readonly hold?: () => Answer; readonly create?: (name: string) => Answer; readonly identity?: string; readonly destination?: SecretDestination; readonly remoteSecrets?: boolean; readonly sites?: boolean } = {}) {
  const created: Array<{ name: unknown; value: unknown; machine?: unknown; domain?: unknown }> = [];
  const holdComposerSecret = vi.fn(async (_thread: string, _value: string, _id: string) => options.hold?.() ?? { ok: false, error: { reason: "not_available", message: "" } });
  const client = {
    getSnapshot: () => ({ connection: "open", state: { cards: {} } }),
    subscribe: () => () => {},
    setDocumentHidden: () => {},
    watchHostStatus: (cb: (status: Record<string, unknown>) => void) => (cb({ secrets: true }), () => {}),
    watchHostCapability: (field: string, cb: (on: boolean) => void) => (cb(field === "remoteSecrets" && options.remoteSecrets === true), () => {}),
    holdComposerSecret,
    command: async (body: Record<string, unknown>) => {
      created.push({ name: body.name, value: body.value, ...(body.domain && options.sites ? { domain: body.domain } : {}), ...(body.machine ? { machine: body.machine } : {}) });
      const answer = options.create?.(String(body.name)) ?? { ok: true };
      return answer.ok ? { ok: true, value: { secret: { id: "v", name: body.name, scope: "global", source: "local_vault", createdAt: "2026-12-20T00:00:00.000Z" } } } : answer;
    },
  } as unknown as HostClient;
  const editor = createRef<ComposerEditorHandle>();
  const large: string[] = [];
  const sent: string[] = [];
  const send = () => sendUnlessHeld(editor, undefined, () => void sent.push(editor.current!.getValue()));
  let set: { disabled: (on: boolean) => void; rich: (on: boolean) => void; destination: (to: SecretDestination) => void };
  function Harness() {
    const [value, setValue] = useState("");
    const [disabled, setDisabled] = useState(false);
    const [rich, setRich] = useState(false);
    const [destination, setDestination] = useState(options.destination);
    set = { disabled: setDisabled, rich: setRich, destination: setDestination };
    return (
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(0), desktop: false, build: null }} offline={null}>
          <ComposerPromptEditor
            ref={editor}
            draftIdentity={options.identity ?? "thread:" + THREAD + ":draft"}
            value={value}
            placeholder="Write a message"
            enableInlineChips
            disabled={disabled}
            secretDestination={destination}
            richTextEnabled={rich}
            onChange={(next) => {
              setValue(next);
              setComposerDraft(DRAFT, { text: next });
            }}
            onLargePaste={(text) => large.push(text)}
            onRemoveLargePaste={() => {}}
            onSubmit={send}
          />
        </HostProvider>
      </V1I18n>
    );
  }
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  cleanup = () => act(() => root.unmount());
  act(() => root.render(<Harness />));
  const transfer = async (type: "paste" | "drop", text: string, html = "", uri = "") => {
    const prose = container.querySelector<HTMLElement>(".ProseMirror")!;
    const event = new Event(type, { bubbles: true, cancelable: true });
    const data = { getData: (kind: string) => (kind === "text/plain" ? text : kind === "text/html" ? html : kind === "text/uri-list" ? uri : ""), files: [], items: [], types: ["text/plain"] };
    Object.defineProperties(event, { clipboardData: { value: data }, dataTransfer: { value: data }, clientX: { value: 0 }, clientY: { value: 0 } });
    await act(async () => {
      prose.dispatchEvent(event);
      expect(event.defaultPrevented).toBe(true);
      await vi.dynamicImportSettled();
    });
    await act(async () => { await vi.dynamicImportSettled(); });
  };
  return { client, container, created, editor, holdComposerSecret, large, send, sent, set: set!, transfer, text: () => editor.current!.getValue() };
}

const action = (name: string) => document.querySelector<HTMLButtonElement>('[data-shield-action="' + name + '"]');
async function choose(name: string) {
  await act(async () => {
    action(name)!.focus();
    action(name)!.click();
    await vi.dynamicImportSettled();
  });
}
const nameFields = () => document.querySelectorAll<HTMLInputElement>('[data-composer-secret-shield] input:not([name^="site:"])');
const stored = () => Object.values({ ...window.localStorage }).join("\n");

describe("a pasted key", () => {
  it("reaches no editor text, draft, storage or attribute before a choice, also behind hidden characters", async () => {
    const view = mount();
    const states: string[] = [];
    const observer = new MutationObserver(() => states.push(document.body.innerHTML));
    observer.observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true });
    await view.transfer("paste", "Deploy with sk-\u202Eproj-998877\u200B665544\u00AD33221100abcd now");
    flushComposerDraftPersistence();
    observer.disconnect();
    expect(view.text()).toBe("");
    expect(view.container.textContent).toContain("sk-••••abcd");
    expect(states.filter((html) => html.includes("99887766554433221100abcd"))).toEqual([]);
    expect(stored()).not.toContain("99887766554433221100abcd");
    await choose("redact");
    expect(view.text()).toBe("Deploy with [REDACTED:openai-style-key] now");
    expect(document.querySelector("[data-composer-secret-shield]")).toBeNull();
  });

  it("waits the same way when it is dropped, and goes in as text only on request", async () => {
    document.elementFromPoint ??= () => null;
    const view = mount();
    await view.transfer("drop", "token " + KEY);
    expect(view.text()).toBe("");
    await choose("as-is");
    expect(view.text()).toBe("token " + KEY);
  });

  it("is saved under the chosen name, once also when another key fails first, and the message carries the references", async () => {
    let taken = true;
    const view = mount({ create: (name) => (taken && name === "DEPLOY" ? { ok: false, error: { reason: "already_exists", message: "taken" } } : { ok: true }) });
    await view.transfer("paste", "use " + OTHER_KEY + " and " + KEY);
    await choose("save");
    const names = nameFields();
    expect(document.activeElement).toBe(names[0]);
    names[0]!.value = "FIRST";
    names[1]!.value = "DEPLOY";
    await choose("save");
    expect(document.querySelector("[data-shield-problem]")?.textContent).toContain("DEPLOY");
    expect([names[0]!.readOnly, names[1]!.readOnly]).toEqual([true, false]);
    expect(view.text()).toBe("");
    taken = false;
    await choose("save");
    expect(view.created).toEqual([{ name: "FIRST", value: OTHER_KEY }, { name: "DEPLOY", value: KEY }, { name: "DEPLOY", value: KEY }]);
    expect(view.text()).toBe("use vault:FIRST and vault:DEPLOY");
    expect([...view.container.querySelectorAll('[data-composer-chip="secret"]')].map((chip) => chip.firstElementChild?.textContent)).toEqual(["FIRST", "DEPLOY"]);
  });

  it("is held once with one request id for every try, and the message carries the host's id", async () => {
    let full = true;
    const view = mount({ hold: () => (full ? { ok: false, error: { reason: "store_failed", message: "" } } : { ok: true, value: { vault: { type: "held", heldId: HELD, expiresAt: "2099-01-01T00:00:00Z" } } }) });
    await view.transfer("paste", KEY);
    await choose("hold");
    expect(view.text()).toBe("");
    full = false;
    await choose("hold");
    expect(view.text()).toBe(HELD);
    expect(new Set(view.holdComposerSecret.mock.calls.map((call) => call[2])).size).toBe(1);
    expect(view.holdComposerSecret.mock.calls[0]?.slice(0, 2)).toEqual([THREAD, KEY]);
  });

  it("offers no hold where the host cannot do it", async () => {
    const view = mount();
    await view.transfer("paste", KEY);
    await choose("hold");
    expect(action("hold")).toBeNull();
    expect(action("save")).not.toBeNull();
    cleanup?.();
    const fresh = mount({ identity: "thread:new:draft" });
    await fresh.transfer("paste", KEY);
    expect(action("hold")).toBeNull();
  });

  it.each([true, false])("goes to the Vault of the machine that runs the thread, or nowhere (supported: %s)", async (remoteSecrets) => {
    const machine = { nodeId: "node_mini", name: "Mac mini" };
    const remote = threadKey(THREAD, machine);
    const cases: ReadonlyArray<[string, SecretDestination]> = [["thread:" + remote + ":draft", null], ["thread:" + remote + ":retry:run_1:msg_1", null], ["side:" + remote + ":msg_1", null], ["thread:new:draft", machine], ["bot:b1:draft", remote]];
    for (const [identity, destination] of cases) {
      const view = mount({ destination, remoteSecrets, identity });
      await view.transfer("paste", KEY);
      expect(action("hold")).toBeNull();
      expect(action("save")!.textContent).toMatch(/Mac mini|node_mini/);
      expect(action("save")!.disabled).toBe(!remoteSecrets);
      if (remoteSecrets) {
        await choose("save");
        await choose("save");
      } else act(() => document.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
      expect(view.created.map((saved) => (saved.machine as { nodeId: string }).nodeId)).toEqual(remoteSecrets ? ["node_mini"] : []);
      cleanup?.();
    }
  });

  it("is saved again when the machine of a new thread changes after a part was saved", async () => {
    let taken = true;
    const view = mount({ identity: "thread:new:draft", destination: { nodeId: "node_mini", name: "Mac mini" }, remoteSecrets: true, create: (name) => (taken && name === "SECOND" ? { ok: false, error: { reason: "already_exists", message: "" } } : { ok: true }) });
    await view.transfer("paste", KEY + " " + OTHER_KEY);
    await choose("save");
    const names = nameFields();
    names[0]!.value = "FIRST";
    names[1]!.value = "SECOND";
    await choose("save");
    taken = false;
    act(() => view.set.destination({ nodeId: "node_studio", name: "Mac Studio" }));
    await choose("save");
    expect(view.created.map((saved) => [saved.name, (saved.machine as { nodeId: string }).nodeId])).toEqual([["FIRST", "node_mini"], ["SECOND", "node_mini"], ["FIRST", "node_studio"], ["SECOND", "node_studio"]]);
  });

  it("stays on this machine for a local thread, also while the next new thread is set to another one", async () => {
    const view = mount({ destination: { nodeId: "node_mini", name: "Mac mini" }, remoteSecrets: true });
    await view.transfer("paste", KEY);
    await choose("save");
    await choose("save");
    expect(view.created).toHaveLength(1);
    expect(view.created[0]).not.toHaveProperty("machine");
  });

  it("stays out of a collapsed paste, with every key replaced", async () => {
    const view = mount();
    const lines = Array.from({ length: 28 }, (_, i) => "LINE_" + i + "=value_" + i);
    lines[4] = "A=" + OTHER_KEY;
    lines[9] = "B=" + KEY;
    await view.transfer("paste", lines.join("\n"));
    expect(view.large).toEqual([]);
    await choose("redact");
    expect(view.large).toHaveLength(1);
    expect(view.large[0]).toContain("A=[REDACTED:openai-style-key]");
    expect(view.large[0]).toContain("B=[REDACTED:github-token]");
  });

  it.each(["paste", "drop"] as const)("waits when only the formatted content of a %s holds it", async (type) => {
    document.elementFromPoint ??= () => null;
    const view = mount();
    await view.transfer(type, "", "<p>use <b>ghp_</b>" + KEY.slice(4) + "</p>");
    expect(view.text()).toBe("");
    await choose("cancel");
    expect(view.text()).toBe("");
    await view.transfer(type, "harmless", "<p>use " + KEY + "</p>");
    await choose("redact");
    expect(view.text()).toBe("use [REDACTED:github-token]");
    await view.transfer(type, "token\u200B" + KEY);
    await choose("cancel");
    await view.transfer(type, "", "", "https://example.com/?key=" + KEY);
    await choose("cancel");
    expect(view.text()).toBe("use [REDACTED:github-token]");
  });

  it("is refused as the name of the entry, and nothing is saved", async () => {
    const view = mount();
    await view.transfer("paste", KEY);
    await choose("save");
    const name = document.querySelector<HTMLInputElement>("[data-composer-secret-shield] input")!;
    for (const refused of [KEY, "MY-" + KEY, OTHER_KEY, "glpat-AbCdEf1234567890GhIjKl", "MY KEY]"]) {
      name.value = refused;
      await choose("save");
      expect(document.querySelector("[data-shield-problem]")).not.toBeNull();
    }
    expect([view.created, view.text()]).toEqual([[], ""]);
  });

  it("keeps waiting while the composer is locked or rebuilt, and a second paste waits behind it", async () => {
    const view = mount();
    await view.transfer("paste", "first " + KEY + " ");
    await view.transfer("paste", "second " + OTHER_KEY);
    act(() => view.set.disabled(true));
    expect(action("save")!.disabled).toBe(true);
    act(() => { view.set.disabled(false); view.set.rich(true); });
    await choose("redact");
    expect(view.text().trim()).toBe("first [REDACTED:github-token]");
    await choose("redact");
    expect(view.text()).toBe("first [REDACTED:github-token] second [REDACTED:openai-style-key]");
    expect(action("save")).toBeNull();
  });

  it("stays inside a code block as text", async () => {
    const view = mount();
    act(() => view.set.rich(true));
    act(() => view.editor.current!.setValue("~~~\nX=\n~~~".replaceAll("~", "\u0060")));
    await view.transfer("paste", KEY + " tail\nnext");
    await choose("save");
    await choose("save");
    expect(view.text().split("\n").slice(1, 3)).toEqual(["X=vault:" + String(view.created[0]!.name) + " tail", "next"]);
  });

  it("cannot be forged by a chip on a copied page", async () => {
    const view = mount();
    const chip = (source: string) => '<span data-composer-secret="" source="' + source + '" label="OPENAI_KEY">OPENAI_KEY</span>';
    await view.transfer("paste", "", "<p>" + chip("vault:OPENAI_KEY " + KEY) + "</p>");
    expect(view.text()).toBe("OPENAI_KEY");
  });

  it("fills the one open card and leaves only the text around it, once the message is free again", async () => {
    const request = secretRequestDraftKey(THREAD, "req_1");
    const form = document.body.appendChild(document.createElement("form"));
    form.id = "card-form";
    form.appendChild(document.createElement("input"));
    const view = mount();
    const unregister = registerVisibleSecretCard({ threadId: THREAD, requestKey: request, formId: "card-form" });
    await view.transfer("paste", "for " + KEY);
    act(() => view.set.disabled(true));
    let other = () => {};
    act(() => { other = registerVisibleSecretCard({ threadId: THREAD, requestKey: "second", formId: "none" }); });
    expect(action("fill")).toBeNull();
    act(() => other());
    await choose("fill");
    expect(secretRequestDrafts.read(request).secret).toBe(KEY);
    expect(document.activeElement).toBe(form.firstElementChild);
    expect(view.text()).toBe("");
    act(() => view.set.disabled(false));
    await choose("redact");
    expect(view.text()).toBe("for [REDACTED:github-token]");
    act(() => {
      unregister();
      secretRequestDrafts.clear(request);
    });
  });
});

it("is saved with the site that it belongs to, and a text that is no site is refused", async () => {
  const view = mount({ sites: true });
  await view.transfer("paste", KEY + " " + OTHER_KEY);
  await choose("save");
  const [first, second] = document.querySelectorAll<HTMLInputElement>('[name^="site:"]');
  expect([first!.value, second!.value]).toEqual(["api.github.com", "api.openai.com"]);
  first!.value = "http://plain.example.com";
  await choose("save");
  expect(view.created).toEqual([]);
  first!.value = "https://git.example.com:8443/api";
  await choose("save");
  expect(view.created.map((saved) => saved.domain)).toEqual(["https://git.example.com:8443", "api.openai.com"]);
});

describe("a message with a typed key", () => {
  const type = (view: ReturnType<typeof mount>, text: string) => act(() => view.editor.current!.insertText(text));
  const send = (view: ReturnType<typeof mount>) => act(async () => { view.send(); await vi.dynamicImportSettled(); });

  it("waits before it is sent, and goes out once with the key replaced where it stands", async () => {
    const view = mount();
    act(() => view.set.rich(true));
    act(() => view.editor.current!.setValue("**first** line\n\nuse " + KEY + " twice " + KEY + " ok"));
    await send(view);
    await send(view);
    expect(view.sent).toEqual([]);
    expect(document.querySelectorAll("[data-composer-secret-shield]")).toHaveLength(1);
    await choose("redact");
    expect(view.sent).toEqual(["**first** line\n\nuse [REDACTED:github-token] twice [REDACTED:github-token] ok"]);
  });

  it("carries the reference and its chip after a save", async () => {
    const view = mount();
    type(view, "use " + KEY + " now");
    await send(view);
    await choose("save");
    nameFields()[0]!.value = "DEPLOY";
    await choose("save");
    expect(view.sent).toEqual(["use vault:DEPLOY now"]);
    expect(view.container.querySelector('[data-composer-chip="secret"]')).not.toBeNull();
  });

  it("goes where it was sent last, and never as another text than the one that was asked about", async () => {
    const view = mount();
    type(view, "use " + KEY);
    await send(view);
    const toMain = vi.fn();
    act(() => { view.editor.current!.holdForSecrets!(undefined, toMain); });
    await choose("as-is");
    expect([view.sent, toMain.mock.calls.length]).toEqual([[], 1]);
    act(() => view.editor.current!.setValue("use " + OTHER_KEY));
    await send(view);
    act(() => view.editor.current!.setValue("another draft"));
    expect(action("as-is")).toBeNull();
  });

  it("is sent as it is only on request, and that key is not asked about again here", async () => {
    const view = mount();
    type(view, "use " + KEY);
    await send(view);
    await choose("as-is");
    await send(view);
    expect(view.sent).toEqual(["use " + KEY, "use " + KEY]);
    type(view, " and " + OTHER_KEY);
    await send(view);
    expect(view.sent).toHaveLength(2);
    expect(action("as-is")).not.toBeNull();
  });

  it("stops waiting when the person writes on or cancels, and ordinary text is sent at once", async () => {
    const view = mount();
    type(view, "use " + KEY);
    await send(view);
    type(view, " more");
    expect(action("save")).toBeNull();
    await send(view);
    await choose("cancel");
    expect(document.activeElement).toBe(view.container.querySelector(".ProseMirror"));
    expect([view.sent, view.text()]).toEqual([[], "use " + KEY + " more"]);
    act(() => view.editor.current!.setValue("a task-list"));
    await send(view);
    expect(view.sent).toEqual(["a task-list"]);
  });
});

it("waits in an open cloud session too", async () => {
  const acted: unknown[] = [];
  const thread = {
    key: "cloud:s1", session: { id: "s1", url: null, lifecycle: "idle", providerId: "devinCloud" }, provider: { label: "Devin", driver: "devin" }, machine: null, can: { send: true },
    busy: null, steps: [], message: {}, wakes: false, failure: null, checks: false, check: () => {}, act: async (step: unknown) => { acted.push(step); return true; },
  } as unknown as OpenCloudThread;
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  cleanup = () => act(() => root.unmount());
  act(() => root.render(<V1I18n><CloudThreadComposer thread={thread} stopping={false} onStopping={() => {}} onStartNew={() => {}} /></V1I18n>));
  const prose = container.querySelector<HTMLElement & { editor: { commands: { insertContent: (text: string) => void } } }>(".ProseMirror")!;
  act(() => prose.editor.commands.insertContent("use " + KEY));
  await act(async () => { container.querySelector<HTMLButtonElement>('[data-cloud-step="send"] button')!.click(); await vi.dynamicImportSettled(); });
  expect(acted).toEqual([]);
  await choose("redact");
  expect(acted).toEqual([{ kind: "send", text: "use [REDACTED:github-token]" }]);
});

/** A host whose answer to a save comes when the test wants it. */
function slowSave() {
  const created: unknown[] = [];
  let release = () => {};
  const { client } = mount();
  cleanup?.();
  const command = (body: Record<string, unknown>) => new Promise((resolve) => {
    created.push(body.name);
    release = () => resolve({ ok: true, value: { secret: { id: "v", name: body.name, scope: "global", source: "local_vault", createdAt: "2026-12-20T00:00:00.000Z" } } });
  });
  return { client: { ...client, command } as unknown as HostClient, created, release: () => release() };
}

it("waits when an earlier message is edited and sent again", async () => {
  const sent: string[] = [];
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  cleanup = () => act(() => root.unmount());
  const { client, created, release } = slowSave();
  const request = { threadId: THREAD, targetRunId: "r1", messageId: "m1", messageText: "Old text", checkpointTurn: null };
  const render = (isWorking: boolean) => act(() => root.render(<V1I18n><HostProvider value={{ client, now: () => new Date(0), desktop: false, build: null }} offline={null}><UserMessageInlineEditor request={request} isWorking={isWorking} busy={false} checkpointPending={null} onCancel={() => {}} onConfirm={async ({ newText }) => { sent.push(newText); }} onRestoreFilesOnly={async () => {}} /></HostProvider></V1I18n>));
  render(false);
  const box = container.querySelector("textarea")!;
  const write = (text: string) => act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const resend = () => act(async () => { container.querySelector<HTMLButtonElement>("[data-user-message-resend]")!.click(); await vi.dynamicImportSettled(); });
  write("use " + KEY);
  await resend();
  expect([sent, action("redact") !== null]).toEqual([[], true]);
  write("use " + KEY + " now");
  expect(action("redact")).toBeNull();
  await resend();
  await choose("cancel");
  expect([sent, box.value, document.activeElement === box]).toEqual([[], "use " + KEY + " now", true]);
  await resend();
  await choose("redact");
  expect([sent, box.value]).toEqual([["use [REDACTED:github-token] now"], "use [REDACTED:github-token] now"]);
  write("use " + KEY);
  await resend();
  await choose("save");
  await choose("save");
  // A run starts before the save has an answer. The text waits until it can go out, and nothing is saved twice.
  render(true);
  await act(async () => release());
  expect([sent.length, box.value]).toEqual([1, "use " + KEY]);
  render(false);
  await choose("save");
  expect([sent.at(-1), box.value, created.length]).toEqual(["use vault:GITHUB_TOKEN_MNOP", "use vault:GITHUB_TOKEN_MNOP", 1]);
  write("use " + KEY);
  await resend();
  await choose("as-is");
  expect(sent.at(-1)).toBe("use " + KEY);
});

it("asks where a key from the Add secret dialog goes, and never shows it", async () => {
  const view = mount();
  await act(async () => {
    view.editor.current!.openAddSecret!();
    await vi.dynamicImportSettled();
  });
  const [value, name] = document.querySelectorAll<HTMLInputElement>("[data-add-secret-dialog] input");
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(value, "STRIPE_KEY=plain-value-1234");
    value!.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(name!.value).toBe("STRIPE_KEY");
  await act(async () => { value!.form!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
  expect(document.body.innerHTML).not.toContain("plain-value-1234");
  await choose("save");
  await choose("save");
  expect(view.created).toEqual([{ name: "STRIPE_KEY", value: "plain-value-1234" }]);
  expect(view.text().trim()).toBe("vault:STRIPE_KEY");
});

it("drops a held reference from a restored draft once the host has forgotten it", () => {
  const chip = { source: HELD, label: "KEY", expiresAt: "2026-12-31T10:15:00Z" };
  const chips = readDraftChips({ pullRequestChips: [], skillChips: [], secretChips: [chip, { source: 1 }] })!.secretChips!;
  expect(chips).toEqual([chip]);
  const before = Date.parse("2026-12-31T10:14:59Z");
  expect(withoutExpiredSecrets("use " + HELD, chips, before)).toBe("use " + HELD);
  expect(withoutExpiredSecrets("use " + HELD, chips, before + 1000)).toBe("use ");
  expect(withoutExpiredSecrets("use " + HELD, [], before)).toBe("use ");
  setComposerDraft(DRAFT, { text: "vault:NAME" });
  expect(getComposerDraft(DRAFT).text).toBe("vault:NAME");
});

it("warns after a key was sent, names the provider and never shows the key", async () => {
  const view = mount();
  await act(async () => {
    await noteSentSecrets(THREAD, "here it is " + KEY);
    await vi.dynamicImportSettled();
  });
  const notice = view.container.querySelector("[data-sent-secret-notice]");
  expect(notice?.textContent).toContain("GitHub");
  expect(notice?.textContent).not.toContain(KEY);
});
