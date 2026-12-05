import type * as Socket from "effect/socket/Socket";
import type { ClientFrame, HostFrame, PhoneHello } from "../frames.ts";

type Result = Extract<HostFrame, { type: "command_result" }>;
type WithoutSubId<T> = T extends { subId: string } ? Omit<T, "subId"> : T extends { type: "error" } ? Omit<T, "subId" | "reqId"> : never;
type SubType =
  | "subscribe_cards"
  | "subscribe_fleet"
  | "subscribe_fleet_summary"
  | "subscribe_thread"
  | "subscribe_projects"
  | "subscribe_inbox"
  | "subscribe_terminal"
  | "subscribe_providers"
  | "subscribe_settings"
  | "subscribe_host_status"
  | "subscribe_usage"
  | "subscribe_memory"
  | "subscribe_storage_cleanup"
  | "subscribe_vcs_status"
  | "subscribe_vcs_branch"
  | "subscribe_preview_frames";
type SubHandler<K extends SubType> =
  | Array<WithoutSubId<HostFrame>>
  | ((frame: Extract<ClientFrame, { type: K }>) => Array<WithoutSubId<HostFrame>>);
type Options = {
  hello?: unknown;
  command?: (frame: Extract<ClientFrame, { clientRequestId: string }>) => Omit<Result, "reqId"> | undefined;
  queryUsage?: (
    frame: Extract<ClientFrame, { type: "query_usage" }>,
  ) => Omit<Result, "reqId"> | { type: "error"; code: string; message: string } | undefined;
  liveViewInput?: (
    frame: Extract<ClientFrame, { type: "live_view_input" }>,
  ) => Omit<Result, "reqId"> | { type: "error"; code: string; message: string } | undefined;
  subscriptions?: { [K in SubType]?: SubHandler<K> };
  read?: (frame: ClientFrame) => HostFrame | undefined;
  onSend?: (frame: ClientFrame, helpers: { push: (frame: unknown) => void; drop: (code?: number, reason?: string) => void }) => void;
};
const resolveSubscription = (
  subs: Options["subscriptions"],
  frame: Extract<ClientFrame, { type: SubType }>,
): ReadonlyArray<WithoutSubId<HostFrame>> => {
  switch (frame.type) {
    case "subscribe_fleet": {
      const entry = subs?.subscribe_fleet;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_fleet_summary": {
      const entry = subs?.subscribe_fleet_summary;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_cards": {
      const entry = subs?.subscribe_cards;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_thread": {
      const entry = subs?.subscribe_thread;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_projects": {
      const entry = subs?.subscribe_projects;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_inbox": {
      const entry = subs?.subscribe_inbox;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_terminal": {
      const entry = subs?.subscribe_terminal;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_providers": {
      const entry = subs?.subscribe_providers;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_settings": {
      const entry = subs?.subscribe_settings;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_host_status": {
      const entry = subs?.subscribe_host_status;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_usage": {
      const entry = subs?.subscribe_usage;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_memory": {
      const entry = subs?.subscribe_memory;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_storage_cleanup": {
      const entry = subs?.subscribe_storage_cleanup;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_vcs_status": {
      const entry = subs?.subscribe_vcs_status;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_vcs_branch": {
      const entry = subs?.subscribe_vcs_branch;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
    case "subscribe_preview_frames": {
      const entry = subs?.subscribe_preview_frames;
      return typeof entry === "function" ? entry(frame) : (entry ?? []);
    }
  }
};
const canonical = (value: unknown): string => JSON.stringify(value, (_key, v: unknown) => {
  if (!v || typeof v !== "object" || Array.isArray(v)) return v;
  return Object.fromEntries(Object.entries(v).sort(([a], [b]) => a.localeCompare(b)));
});
const defaultHello: PhoneHello = { type: "phone_hello", hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" }, environmentId: "machine", label: "Machine", phoneId: "abcdefghijklmnopqrstuvwxyz" };
export function makeHostDouble(options: Options = {}) {
  const listeners = new Map<string, Set<(event: Socket.WebSocketEvent) => void>>();
  const sent: ClientFrame[] = [];
  const cache = new Map<string, { body: string; result: Omit<Result, "reqId"> }>();
  let state = 1;
  const dispatch = (type: string, event: Socket.WebSocketEvent) => { for (const listener of listeners.get(type) ?? []) listener(event); };
  const push = (frame: unknown) => { if (state === 1) dispatch("message", { type: "message", data: JSON.stringify(frame) }); };
  const drop = (code = 1006, reason = "dropped") => { if (state >= 2) return; state = 3; dispatch("close", { type: "close", code, reason }); };
  const socket: Socket.WebSocketLike = {
    get readyState() { return state; },
    addEventListener(type, listener) { let set = listeners.get(type); if (!set) listeners.set(type, set = new Set()); set.add(listener); },
    removeEventListener(type, listener) { listeners.get(type)?.delete(listener); },
    close(code = 1000, reason = "") { drop(code, reason); },
    send(data) {
      if (state !== 1) return;
      const frame = JSON.parse(typeof data === "string" ? data : new TextDecoder().decode(data)) as ClientFrame;
      sent.push(frame);
      let pushedInOnSend = false;
      const trackingPush = (reply: unknown) => {
        pushedInOnSend = true;
        push(reply);
      };
      options.onSend?.(frame, { push: trackingPush, drop });
      if ("clientRequestId" in frame) {
        const { reqId, clientRequestId, ...body } = frame;
        const key = canonical(body);
        const prior = cache.get(clientRequestId);
        const result: Omit<Result, "reqId"> | undefined = prior ? prior.body === key ? prior.result : { type: "command_result", ok: false, error: { code: "conflict", reason: "idempotency_conflict", message: "Different arguments", retryable: false } } : options.command ? options.command(frame) : { type: "command_result", ok: true };
        if (result) { if (!prior) cache.set(clientRequestId, { body: key, result }); push({ ...result, reqId }); }
      } else if (frame.type === "query_usage") {
        if (options.queryUsage) {
          const answer = options.queryUsage(frame);
          if (answer) push({ ...answer, reqId: frame.reqId });
        } else if (!pushedInOnSend) {
          push({
            type: "error",
            reqId: frame.reqId,
            code: "not_available",
            message: "usage ledger not configured in host double",
          });
        }
      } else if (frame.type === "live_view_input") {
        if (options.liveViewInput) {
          const answer = options.liveViewInput(frame);
          if (answer) push({ ...answer, reqId: frame.reqId });
        } else if (!pushedInOnSend) {
          push({ type: "command_result", reqId: frame.reqId, ok: true, value: { liveViewInput: {} } });
        }
      } else if (
        frame.type === "subscribe_cards" ||
        frame.type === "subscribe_fleet" ||
        frame.type === "subscribe_fleet_summary" ||
        frame.type === "subscribe_thread" ||
        frame.type === "subscribe_projects" ||
        frame.type === "subscribe_inbox" ||
        frame.type === "subscribe_terminal" ||
        frame.type === "subscribe_providers" ||
        frame.type === "subscribe_host_status" ||
        frame.type === "subscribe_usage" ||
        frame.type === "subscribe_memory" ||
        frame.type === "subscribe_storage_cleanup" ||
        frame.type === "subscribe_vcs_status" ||
        frame.type === "subscribe_vcs_branch" ||
        frame.type === "subscribe_preview_frames"
      ) {
        const items = resolveSubscription(options.subscriptions, frame);
        if (items.length > 0) {
          for (const item of items) push({ ...item, subId: frame.subId });
        } else if (
          frame.type === "subscribe_host_status" &&
          !pushedInOnSend &&
          !options.subscriptions?.subscribe_host_status
        ) {
          // A host without a status feed answers like this (goat2-host ws/mod.rs SubscribeHostStatus).
          push({
            type: "error",
            subId: frame.subId,
            code: "not_available",
            message: "this feed is not available yet",
          });
        } else if (
          frame.type === "subscribe_fleet_summary" &&
          !pushedInOnSend &&
          !options.subscriptions?.subscribe_fleet_summary
        ) {
          // A host whose fleet feed is off refuses both fleet feeds (goat2-host-ws fleet_summary "not_available").
          push({ type: "error", subId: frame.subId, code: "not_available", message: "the fleet feed is off" });
        } else if (
          frame.type === "subscribe_usage" &&
          !pushedInOnSend &&
          !options.subscriptions?.subscribe_usage
        ) {
          push({
            type: "error",
            subId: frame.subId,
            code: "unknown_frame",
            message: "Unknown frame type: subscribe_usage",
          });
        }
      } else if (
        frame.type === "read_page" ||
        frame.type === "vcs_commits" ||
        frame.type === "vcs_diff" ||
        frame.type === "vcs_patch" ||
        frame.type === "vcs_diff_file_contents"
      ) {
        const answer = options.read
          ? options.read(frame)
          : frame.type === "read_page"
            ? { type: "page", reqId: frame.reqId, threadId: frame.threadId, lines: [], hasMore: false }
            : undefined;
        if (answer) push({ ...answer, reqId: frame.reqId });
      }
    },
  };
  queueMicrotask(() => push(options.hello ?? defaultHello));
  return { socket, sent, push, drop, raw(data: unknown) { dispatch("message", { type: "message", data }); } };
}
