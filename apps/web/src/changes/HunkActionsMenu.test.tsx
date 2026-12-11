// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "../host/client";
import type { ConnectionState, Transport } from "../host/transport";
import { memoryStorage } from "../host/outbox";
import { HostProvider } from "../host/HostProvider";
import { getRenderablePatch } from "../lib/diffRendering";
import { toastManager } from "../components/ui/toast";
import { V1I18n } from "../i18n";
import { HunkActionsMenu } from "./HunkActionsMenu";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}

class ScriptedTransport implements Transport {
  private readonly handler: (frame: ClientFrame, emit: (frame: HostFrame) => void) => void;
  state: ConnectionState = "closed";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(frame: HostFrame) => void>();
  private stateCbs = new Set<(state: ConnectionState) => void>();
  constructor(handler: (frame: ClientFrame, emit: (frame: HostFrame) => void) => void) {
    this.handler = handler;
  }
  send(frame: ClientFrame) {
    this.sent.push(frame);
    this.handler(frame, (reply) => this.emit(reply));
  }
  onFrame(cb: (frame: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => void this.frameCbs.delete(cb);
  }
  onState(cb: (state: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => void this.stateCbs.delete(cb);
  }
  open() {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  close() {
    this.state = "closed";
    for (const cb of this.stateCbs) cb("closed");
  }
}

const PATCH = [
  "diff --git a/src/app.ts b/src/app.ts",
  "--- a/src/app.ts",
  "+++ b/src/app.ts",
  "@@ -1,3 +1,3 @@",
  " line1",
  "-line2",
  "+LINE2",
  " line3",
  "@@ -20,3 +20,3 @@",
  " line20",
  "-line21",
  "+LINE21",
  " line22",
  "",
].join("\n");

function fileDiff() {
  const renderable = getRenderablePatch(PATCH, "hunk-menu-test", { compactPartialHunkOffsets: true });
  if (renderable?.kind !== "files") throw new Error("patch did not parse");
  return renderable.files[0]!;
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
  vi.restoreAllMocks();
});

type ApplyFrame = ClientFrame & { type: "git_apply_patch" };

function mount(props: {
  scope: string;
  exact?: boolean;
  reply?: (frame: ApplyFrame) => HostFrame;
  /** Frames this returns true for are answered only when the test calls the stored release. */
  hold?: (frame: ApplyFrame) => boolean;
}) {
  const onApplied = vi.fn();
  const onShowWhitespace = vi.fn();
  const held: Array<() => void> = [];
  const transport = new ScriptedTransport((frame, emit) => {
    if (frame.type !== "git_apply_patch") return;
    const answer =
      props.reply?.(frame) ??
      ({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitApplyPatch: { action: frame.action, files: ["src/app.ts"] } } } as HostFrame);
    if (props.hold?.(frame)) {
      held.push(() => emit(answer));
      return;
    }
    queueMicrotask(() => emit(answer));
  });
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  transport.open();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  act(() => {
    root!.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <HunkActionsMenu
            fileDiff={fileDiff()}
            scope={props.scope}
            threadId="t-1"
            cwd="/work/repo"
            exact={props.exact ?? true}
            onShowWhitespace={onShowWhitespace}
            onApplied={onApplied}
          />
        </HostProvider>
      </V1I18n>,
    );
  });
  return { transport, onApplied, onShowWhitespace, held };
}

const button = (selector: string) => document.querySelector<HTMLButtonElement>(selector);
const applied = (transport: ScriptedTransport) =>
  transport.sent.filter((frame): frame is ClientFrame & { type: "git_apply_patch" } => frame.type === "git_apply_patch");

async function openMenu() {
  await act(async () => button("[data-hunk-actions-trigger]")!.click());
}

describe("HunkActionsMenu", () => {
  it("is absent outside working-tree and index scopes", () => {
    mount({ scope: "turn" });
    expect(button("[data-hunk-actions-trigger]")).toBeNull();
  });

  it("stages just the chosen hunk and offers Undo", async () => {
    const toast = vi.spyOn(toastManager, "add");
    const { transport, onApplied } = mount({ scope: "unstaged" });
    expect(button("[data-hunk-actions-trigger]")?.textContent).toContain("2 hunks");
    await openMenu();
    const secondRowStage = document.querySelector<HTMLButtonElement>('[data-hunk-actions-row="1"] [data-hunk-action="stage"]')!;
    await act(async () => secondRowStage.click());
    const sent = applied(transport);
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ action: "stage", cwd: "/work/repo", threadId: "t-1" });
    expect(sent[0]!.patch).toContain("@@ -20,3 +20,3 @@");
    expect(sent[0]!.patch).not.toContain("line2\n");
    expect(onApplied).toHaveBeenCalledTimes(1);
    const notice = toast.mock.calls.at(-1)?.[0] as { title?: string; actionProps?: { onClick: () => void } };
    expect(notice.title).toBe("Hunk staged");
    await act(async () => notice.actionProps!.onClick());
    expect(applied(transport).at(-1)).toMatchObject({ action: "unstage", patch: sent[0]!.patch });
    expect(onApplied).toHaveBeenCalledTimes(2);
  });

  it("asks before reverting and undoes a revert by reapplying", async () => {
    const toast = vi.spyOn(toastManager, "add");
    const { transport } = mount({ scope: "uncommitted" });
    await openMenu();
    await act(async () => document.querySelector<HTMLButtonElement>('[data-hunk-actions-row="0"] [data-hunk-action="revert"]')!.click());
    expect(applied(transport)).toHaveLength(0);
    await act(async () => button("[data-hunk-actions-confirm-revert]")!.click());
    expect(applied(transport).at(-1)).toMatchObject({ action: "revert" });
    const notice = toast.mock.calls.at(-1)?.[0] as { actionProps?: { onClick: () => void } };
    await act(async () => notice.actionProps!.onClick());
    expect(applied(transport).at(-1)).toMatchObject({ action: "reapply" });
  });

  it("explains a stale hunk and changes nothing else", async () => {
    const { onApplied } = mount({
      scope: "unstaged",
      reply: (frame) =>
        ({
          type: "command_result",
          reqId: frame.reqId,
          ok: false,
          error: { code: "conflict", reason: "patch_does_not_apply", message: "patch does not apply", retryable: false },
        }) as HostFrame,
    });
    await openMenu();
    await act(async () => document.querySelector<HTMLButtonElement>('[data-hunk-actions-row="0"] [data-hunk-action="stage"]')!.click());
    expect(document.querySelector("[data-hunk-actions-error]")?.textContent).toContain("changed since the diff was read");
    expect(onApplied).not.toHaveBeenCalled();
  });

  it("offers to show whitespace changes instead of acting on an inexact diff", async () => {
    const { transport, onShowWhitespace } = mount({ scope: "staged", exact: false });
    await openMenu();
    expect(document.querySelector("[data-hunk-action]")).toBeNull();
    const show = document.querySelector<HTMLElement>("[data-hunk-actions-whitespace] button")!;
    await act(async () => show.click());
    expect(onShowWhitespace).toHaveBeenCalledTimes(1);
    expect(applied(transport)).toHaveLength(0);
  });

  it("sends one Undo at a time and holds hunk actions until it lands", async () => {
    const toast = vi.spyOn(toastManager, "add");
    const { transport, onApplied, held } = mount({ scope: "unstaged", hold: (frame) => frame.action === "unstage" });
    await openMenu();
    await act(async () => document.querySelector<HTMLButtonElement>('[data-hunk-actions-row="0"] [data-hunk-action="stage"]')!.click());
    expect(applied(transport)).toHaveLength(1);
    const notice = toast.mock.calls.at(-1)?.[0] as { actionProps?: { onClick: () => void } };

    await act(async () => notice.actionProps!.onClick());
    await act(async () => notice.actionProps!.onClick());
    expect(applied(transport).filter((frame) => frame.action === "unstage")).toHaveLength(1);

    await openMenu();
    const stage = document.querySelector<HTMLButtonElement>('[data-hunk-actions-row="1"] [data-hunk-action="stage"]')!;
    expect(stage.disabled).toBe(true);
    await act(async () => stage.click());
    expect(applied(transport)).toHaveLength(2);

    expect(held).toHaveLength(1);
    await act(async () => held[0]!());
    expect(onApplied).toHaveBeenCalledTimes(2);
    expect(document.querySelector<HTMLButtonElement>('[data-hunk-actions-row="1"] [data-hunk-action="stage"]')!.disabled).toBe(false);
  });

  it("decouples toast Undo from an unmounted row lifecycle and ignores repeat clicks after settling (PR-032)", async () => {
    const toast = vi.spyOn(toastManager, "add");
    const { transport, onApplied } = mount({
      scope: "unstaged",
      hold: (frame) => frame.action === "stage" && applied(transport).length >= 2,
    });

    // Stage hunk 0 -> Undo toast created.
    await openMenu();
    await act(async () => document.querySelector<HTMLButtonElement>('[data-hunk-actions-row="0"] [data-hunk-action="stage"]')!.click());
    expect(applied(transport)).toHaveLength(1);
    const notice = toast.mock.calls.at(-1)?.[0] as { actionProps?: { onClick: () => void } };

    // Start a second hunk action (leaving component inFlight=true), then unmount the row (e.g. diff refreshed).
    await openMenu();
    await act(async () => document.querySelector<HTMLButtonElement>('[data-hunk-actions-row="1"] [data-hunk-action="stage"]')!.click());
    expect(applied(transport)).toHaveLength(2);
    act(() => root?.unmount());
    root = null;

    // Clicking Undo on the toast after unmount must STILL apply the reverse patch and refresh via onApplied.
    await act(async () => notice.actionProps!.onClick());
    expect(applied(transport).filter((frame) => frame.action === "unstage")).toHaveLength(1);
    expect(onApplied).toHaveBeenCalledTimes(2);

    // Clicking the same settled Undo toast a second time must be a no-op.
    await act(async () => notice.actionProps!.onClick());
    expect(applied(transport).filter((frame) => frame.action === "unstage")).toHaveLength(1);
  });
});
