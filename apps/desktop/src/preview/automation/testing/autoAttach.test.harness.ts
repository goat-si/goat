// A debugger that keeps auto-attach the way Chromium does (Electron 45 probe, 2026-12-22): one switch per session, a frame
// is reported once while the switch is on, turning it off detaches what it attached, and the tab's own Page.getFrameTree
// and DOMSnapshot leave out frames of other processes.
export interface FakeOopif {
  readonly frameId: string;
  readonly parentFrameId: string;
  /** The session that hosts it; undefined: the tab's own. */
  readonly under?: string;
  readonly url: string;
  readonly ownerBackendNodeId?: number;
  /** The iframe's content box in its parent session's viewport: x, y, width, height. Undefined: not rendered. */
  readonly box?: readonly [number, number, number, number];
  /** What a CSS transform scales the iframe by; box is the scaled one. */
  readonly scale?: readonly [number, number];
}

type Listener = (event: unknown, method: string, params: unknown, sessionId?: string) => void;
type Command = { readonly method: string; readonly params: Record<string, unknown>; readonly sessionId: string | undefined };

export const makeAutoAttachDebugger = (options: {
  readonly oopifs: ReadonlyArray<FakeOopif>;
  readonly answer?: (command: Command) => unknown;
}) => {
  const listeners = new Set<Listener>();
  const commands: Command[] = [];
  const switches = new Map<string, boolean>();
  const live = new Map<string, FakeOopif>();
  let seq = 0;
  const emit = (method: string, params: unknown, sessionId = ""): void => {
    for (const listener of [...listeners]) listener({}, method, params, sessionId);
  };
  const sessionOf = (frameId: string): string | undefined => [...live].find(([, frame]) => frame.frameId === frameId)?.[0];
  const attachFrames = (sessionId: string): void => {
    for (const frame of options.oopifs) {
      const hosting = frame.under === undefined ? "" : sessionOf(frame.under);
      if (hosting !== sessionId || sessionOf(frame.frameId) !== undefined) continue;
      const attached = `${frame.frameId}#${(seq += 1)}`;
      live.set(attached, frame);
      emit(
        "Target.attachedToTarget",
        {
          sessionId: attached,
          targetInfo: { targetId: frame.frameId, type: "iframe", url: frame.url, parentFrameId: frame.parentFrameId },
          waitingForDebugger: false,
        },
        sessionId,
      );
    }
  };
  const detach = (sessionId: string, from: string): void => {
    for (const child of [...live.keys()]) if (live.get(child)?.under === live.get(sessionId)?.frameId) live.delete(child);
    if (live.delete(sessionId)) emit("Target.detachedFromTarget", { sessionId }, from);
    switches.delete(sessionId);
  };
  const debuggee = {
    on: (_event: "message", listener: Listener) => listeners.add(listener),
    off: (_event: "message", listener: Listener) => listeners.delete(listener),
    sendCommand: async (method: string, params: Record<string, unknown> = {}, sessionId?: string): Promise<unknown> => {
      const command = { method, params, sessionId };
      commands.push(command);
      if (sessionId !== undefined && !live.has(sessionId)) throw new Error(`Session with given id not found: ${sessionId}`);
      if (method === "Target.setAutoAttach") {
        const key = sessionId ?? "";
        const wasOn = switches.get(key) === true;
        switches.set(key, params["autoAttach"] === true);
        if (params["autoAttach"] === true && !wasOn) attachFrames(key);
        else if (params["autoAttach"] !== true && key === "") for (const id of [...live.keys()]) detach(id, "");
        return {};
      }
      if (method === "Target.detachFromTarget") {
        detach(String(params["sessionId"]), sessionId ?? "");
        return {};
      }
      const frame = options.oopifs.find((each) => each.frameId === params["frameId"]);
      if (method === "DOM.getFrameOwner" && frame) return { backendNodeId: frame.ownerBackendNodeId ?? 0 };
      if (method === "DOM.getBoxModel") {
        const { box, scale: [scaleX, scaleY] = [1, 1] } = options.oopifs.find((each) => each.ownerBackendNodeId === params["backendNodeId"]) ?? {};
        if (!box) throw new Error("Could not compute box model.");
        const [x, y, width, height] = box;
        const content = [x, y, x + width, y, x + width, y + height, x, y + height];
        return { model: { content, border: content, width: Math.round(width / scaleX), height: Math.round(height / scaleY) } };
      }
      return options.answer?.(command) ?? {};
    },
  };
  return {
    debuggee,
    commands,
    emit,
    sessionOf,
    attachedFrames: () => [...live.values()].map((frame) => frame.frameId),
    autoAttach: () => switches.get("") === true,
    switchCalls: () =>
      commands
        .filter((command) => command.method === "Target.setAutoAttach")
        .map((command) => [command.sessionId ?? "", command.params["autoAttach"], command.params["waitForDebuggerOnStart"]] as const),
    listenerCount: () => listeners.size,
    /** The debugger was detached and attached again: Chromium starts from nothing. */
    dropDebugger: () => {
      live.clear();
      switches.clear();
    },
  };
};

export interface SnapshotNode {
  readonly tag?: string;
  readonly parent: number;
  readonly id: number;
  readonly attrs?: Readonly<Record<string, string>>;
  readonly text?: string;
  readonly bounds?: readonly [number, number, number, number];
  readonly border?: number;
  readonly padding?: number;
  /** Index of the document this iframe hosts. */
  readonly hosts?: number;
  readonly shadow?: "open" | "closed";
}

/** DOMSnapshot.captureSnapshot's answer. styles: SNAPSHOT_STYLES, so the columns are the builder's own. */
export const makeSnapshot = (
  styles: ReadonlyArray<string>,
  documents: ReadonlyArray<{
    readonly frameId: string;
    readonly url: string;
    readonly scroll?: readonly [number, number];
    readonly nodes: ReadonlyArray<SnapshotNode>;
  }>,
) => {
  const strings: string[] = [];
  const s = (value: string): number => {
    const at = strings.indexOf(value);
    return at >= 0 ? at : strings.push(value) - 1;
  };
  const styleOf = (node: SnapshotNode, name: string): string => {
    if (name === "visibility") return "visible";
    if (name === "-webkit-text-security") return "none";
    if (name.startsWith("border-")) return `${node.border ?? 0}px`;
    if (name.startsWith("padding-")) return `${node.padding ?? 0}px`;
    return "";
  };
  return {
    documents: documents.map((doc) => {
      const laidOut = doc.nodes.map((node, index) => ({ node, index })).filter(({ node }) => node.bounds !== undefined);
      const hosting = doc.nodes.map((node, index) => ({ node, index })).filter(({ node }) => node.hosts !== undefined);
      const shadowed = doc.nodes.map((node, index) => ({ node, index })).filter(({ node }) => node.shadow !== undefined);
      return {
        documentURL: s(doc.url),
        frameId: s(doc.frameId),
        scrollOffsetX: doc.scroll?.[0] ?? 0,
        scrollOffsetY: doc.scroll?.[1] ?? 0,
        nodes: {
          parentIndex: doc.nodes.map((node) => node.parent),
          nodeType: doc.nodes.map((node) => (node.text !== undefined ? 3 : 1)),
          nodeName: doc.nodes.map((node) => s(node.tag ?? "#text")),
          backendNodeId: doc.nodes.map((node) => node.id),
          attributes: doc.nodes.map((node) => Object.entries(node.attrs ?? {}).flatMap(([key, value]) => [s(key), s(value)])),
          contentDocumentIndex: { index: hosting.map(({ index }) => index), value: hosting.map(({ node }) => node.hosts as number) },
          shadowRootType: { index: shadowed.map(({ index }) => index), value: shadowed.map(({ node }) => s(node.shadow as string)) },
        },
        layout: {
          nodeIndex: laidOut.map(({ index }) => index),
          styles: laidOut.map(({ node }) => styles.map((name) => s(styleOf(node, name)))),
          bounds: laidOut.map(({ node }) => [...(node.bounds as readonly number[])]),
          text: laidOut.map(({ node }) => (node.text === undefined ? -1 : s(node.text))),
        },
      };
    }),
    strings,
  };
};
