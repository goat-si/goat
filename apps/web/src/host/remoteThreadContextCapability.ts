import { useSyncExternalStore } from "react";
import { createClientWatch, remoteThreadContextMachineNames } from "@goat2/client";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import type { HostClient } from "./client.ts";
import { webT, type WebLocale } from "../i18n/index.ts";

// The record check and the machine names are shared with the host client core (@goat2/client composerContext.ts).
export { hasRemoteThreadContextRecord } from "@goat2/client";

type Watchable = Pick<HostClient, "watchRemoteThreadContextCapability">;

const watch = createClientWatch<"remoteThreadContext", boolean | null>();

const watchable = (client: Watchable | null | undefined): client is Watchable =>
  Boolean(client) && typeof client?.watchRemoteThreadContextCapability === "function";

/** Allow sends while host_status is pending (null). Once it arrives, require explicit remoteThreadContext support. */
export function useRemoteThreadContextSupported(client: Watchable | null | undefined): boolean | null {
  return useSyncExternalStore(
    (onChange) =>
      watchable(client)
        ? watch.subscribe(client, "remoteThreadContext", (emit) => client.watchRemoteThreadContextCapability(emit), onChange)
        : () => {},
    () => (watchable(client) ? watch.read(client, "remoteThreadContext") : null),
    () => null,
  );
}

/** Block remote `@thread` references on older hosts because they would silently strip the machine identifier. */
export function remoteThreadContextUnsupportedError(
  records: ReadonlyArray<ComposerContextRecord>,
  supported: boolean | null,
  locale: WebLocale,
): string | null {
  if (supported !== false || records.length === 0) return null;
  const names = remoteThreadContextMachineNames(records);
  if (names.length === 0) return null;
  return webT("context.remoteThreadUnsupported", { machines: names.join(", ") }, locale);
}
