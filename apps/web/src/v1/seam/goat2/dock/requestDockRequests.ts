// The request dock's two host requests that hold try/finally (useRequestDock.tsx).
import type { RuntimeRequestId } from "@goat2/contracts";
import { readComputerUsePermissions } from "../../../../host/computerUsePermissions.ts";
import { isHelperUnreachable } from "../../../../host/computerUseViewModel.ts";
import type { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { webT } from "../../../../i18n/index.ts";
import type { Goat2ResolveRequest, V1RequestDockInput } from "./useRequestDock.tsx";

// React Compiler cannot compile a hook holding try/finally or a throw inside try, so these two requests keep theirs in
// module functions, statement for statement: their guards clear in the same microtask as before.
export async function checkPermissionsAgain(
  requestId: RuntimeRequestId,
  seq: number,
  { input, hostClient, checkSeqRef, activeRequestIdRef, send, setError, setCheckingPermissions }: {
    readonly input: V1RequestDockInput;
    readonly hostClient: ReturnType<typeof useOptionalHostClient>;
    readonly checkSeqRef: { readonly current: number };
    readonly activeRequestIdRef: { readonly current: string | null };
    readonly send: (body: Goat2ResolveRequest) => Promise<boolean>;
    readonly setError: (error: string | null) => void;
    readonly setCheckingPermissions: (checking: boolean) => void;
  },
): Promise<void> {
  try {
    if (input.onCheckComputerUsePermissions) {
      await input.onCheckComputerUsePermissions();
      return;
    }
    if (hostClient !== null && typeof hostClient.command === "function") {
      const perms = await readComputerUsePermissions(true, (body) => hostClient.command(body));
      if (checkSeqRef.current !== seq || activeRequestIdRef.current !== requestId) return;
      if (perms === null) {
        setError(webT("cua.checkPermissions.failed", undefined, input.locale));
        return;
      }
      if (isHelperUnreachable(perms)) {
        setError(webT("cua.checkPermissions.helperUnreachable", undefined, input.locale));
        return;
      }
      if (perms.state === "ready") {
        await send({ requestId, outcome: "accept" });
        return;
      }
      setError(webT("cua.checkPermissions.stillNeeded", undefined, input.locale));
      return;
    }
    await send({ requestId, outcome: "accept" });
  } catch (err: unknown) {
    if (checkSeqRef.current !== seq || activeRequestIdRef.current !== requestId) return;
    setError(
      err instanceof Error
        ? err.message
        : webT("cua.checkPermissions.failed", undefined, input.locale),
    );
  } finally {
    if (checkSeqRef.current === seq) {
      setCheckingPermissions(false);
    }
  }
}

export async function sendSecretAnswer(
  request: () => Promise<{ readonly ok: boolean; readonly error?: { readonly message?: string | undefined } | null | undefined }>,
  failureMessage: string,
  release: () => void,
): Promise<void> {
  let accepted = false;
  try {
    const result = await request();
    if (!result.ok) {
      throw new Error(result.error?.message || failureMessage);
    }
    accepted = true;
  } finally {
    if (!accepted) release();
  }
}
