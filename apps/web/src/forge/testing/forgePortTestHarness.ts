import { act } from "react";
import { createRoot } from "react-dom/client";
import { ScriptedTransport } from "../../host/__tests__/clientFixtures.ts";
import { threadKey } from "../../host/threadIdentity.ts";
import type { ForgePort } from "../forgePort.ts";
import type { ClientFrame, GitStatusResult, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { memoryStorage } from "../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../host/transport.ts";

export function makeHarness() {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport: Transport = {
    send(frame) { sent.push(frame); },
    onFrame(cb) { frameCb = cb; return () => { frameCb = null; }; },
    onState(cb) { stateCb = cb; return () => { stateCb = null; }; },
    close() {},
  } as Omit<Transport, "state"> as Transport;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  return {
    client,
    sent,
    open: () => stateCb?.("open"),
    close: () => stateCb?.("closed"),
    emit: (frame: HostFrame) => frameCb?.(frame),
  };
}

export type GitHandler = (frame: ClientFrame, emit: (frame: HostFrame) => void) => void;

export function remoteGitClient(
  card: ThreadCard,
  capabilities: { forge: true; remotePanels: true; gitPull?: true },
  handler: GitHandler,
) {
  class GitTransport extends ScriptedTransport {
    override send(frame: ClientFrame) {
      super.send(frame);
      if (frame.type === "subscribe_host_status") {
        this.emit({ type: "host_status", subId: frame.subId, ...capabilities } as HostFrame);
      }
      handler(frame, (reply) => this.emit(reply));
    }
  }

  const transport = new GitTransport("closed");
  const cards = { [threadKey(card.id, card.machine)]: card };
  const client = new HostClient(transport, {
    outbox: memoryStorage(),
    cache: { load: () => ({ cards, bots: {}, lines: {} }), save: () => {} },
    demo: "test",
  });
  transport.open();
  return { client, transport };
}

export function baseGitStatus(insertions = 100, deletions = 2): GitStatusResult {
  return {
    isRepo: true,
    refName: "goat2_live_parity",
    isDefaultRef: false,
    hasUpstream: true,
    hasPrimaryRemote: true,
    aheadCount: 1,
    behindCount: 0,
    aheadOfDefaultCount: 1,
    hasWorkingTreeChanges: insertions > 0 || deletions > 0,
    workingTree: {
      rootPath: "/repo",
      files: [{ path: "apps/web/src/App.tsx", insertions, deletions }],
      insertions,
      deletions,
    },
    pr: null,
  };
}

export function makePort(getGitStatus: ForgePort["getGitStatus"]): ForgePort {
  return {
    isEnabled: () => true,
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus,
    initGit: async () => { throw new Error("not used"); },
    runGitAction: async (input) => ({
      action: input.action,
      branch: { status: "skipped_not_requested" },
      commit: { status: "created", commitSha: "abc1234", subject: "test" },
      push: { status: "skipped_not_requested" },
      pr: { status: "skipped_not_requested" },
    }),
    getThreadPullRequest: async () => ({ pullRequest: null }),
    getPullRequest: async () => {
      throw new Error("unused");
    },
    subscribePullRequest: () => () => {},
  };
}

export function createGitRoot() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  const container = document.createElement("div");
  document.body.append(container);
  return { container, root: createRoot(container) };
}

export async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

export function installRemoteGitDom() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class ResizeObserver { observe() {} unobserve() {} disconnect() {} };
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
  if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
    window.matchMedia = () => ({ matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {},
      addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }) as MediaQueryList;
  }
}
