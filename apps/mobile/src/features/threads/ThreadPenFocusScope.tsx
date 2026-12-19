import { useEffect } from "react";
import { useIsFocused } from "@react-navigation/native";
import { decodeRemoteMachineThreadId } from "@goat2/client";
import type { ScopedThreadRef } from "@goat2/contracts";
import { claimPenActiveScope } from "../../connection/penActiveScope";

/**
 * While this thread's screen is focused, the native frame batcher treats it as the thread on screen: its stream keeps the
 * short batching window and other threads and machines are batched on the longer one. Blur or unmount releases it.
 * A child of the screen, so focus changes never re-render the thread body.
 *
 * A thread on a machine reached through this environment's host has a runtime id (goat2-remote:<node>:<id>); its frames
 * carry the id on that machine, so the scope names that one, on this environment's sockets.
 */
export function ThreadPenFocusScope(props: { readonly threadRef: ScopedThreadRef | null }) {
  const screenIsFocused = useIsFocused();
  const environmentId = props.threadRef?.environmentId;
  const runtimeThreadId = props.threadRef?.threadId;
  const threadId =
    runtimeThreadId === undefined ? undefined : (decodeRemoteMachineThreadId(runtimeThreadId)?.threadId ?? runtimeThreadId);
  useEffect(() => {
    if (!screenIsFocused || environmentId === undefined || threadId === undefined) return;
    return claimPenActiveScope({ environmentId, threadId });
  }, [screenIsFocused, environmentId, threadId]);
  return null;
}
