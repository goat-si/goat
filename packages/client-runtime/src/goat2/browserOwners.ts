// The session's browser owner subscription; the state and its fold are @goat2/client/browser-owners.
import { applyBrowserOwnerFrame, emptyBrowserOwners } from "@goat2/client/browser-owners";
import { Effect, Stream } from "effect";
import { wireThread } from "./remoteThreadIdentity.ts";
import type { Goat2Wire } from "./threadMethod.ts";

/** Subscribe through the selected machine using the remote thread's wire identity. */
export function subscribeBrowserOwners(wire: Goat2Wire, input: { readonly threadId: string }) {
  return Stream.unwrap(wire.hello.pipe(Effect.map((hello) => {
    const initial = emptyBrowserOwners(hello.label);
    const target = wireThread(input.threadId, wire);
    return wire.subscribe({ type: "subscribe_thread", ...target, after: null, compactWindow: true }).pipe(
      Stream.filter((frame) => frame.type === "error"
        ? frame.code === "owner_stream_lagged"
        : "threadId" in frame && frame.threadId === target.threadId && (frame.type === "thread_reset" || frame.type === "browser_tab_owner" || frame.type === "browser_tab_owners_caught_up" || frame.type === "agent_cursor")),
      Stream.scan(() => initial, applyBrowserOwnerFrame),
      Stream.catch(() => Stream.succeed(initial)),
    );
  })));
}
