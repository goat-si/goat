import {
  type CloudAccountSource,
  createCloudAccountService,
  invalidateManagedRelaySessionToken,
  managedRelaySessionAtom,
  readmitConnectKey,
  ManagedRelay,
  setManagedRelaySession,
} from "@goat2/client-runtime/relay";
import {
  reportAtomCommandResult,
  runAtomCommand,
  settleAsyncResult,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import * as Effect from "effect/Effect";

import { clearDisplayData } from "../../persistence/pairedDisplayCache";
import { runtime } from "../../lib/runtime";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  getComposerCloudAccountId,
  restoreCloudComposerDrafts,
} from "../../state/use-composer-drafts";
import {
  releaseAgentAwarenessRelayTokenProvider,
  setAgentAwarenessRelayTokenProvider,
  unregisterAgentAwarenessDeviceForCurrentUser,
} from "../agent-awareness/remoteRegistration";
import {
  getKeptSummaryPersistence,
  observeKeptSummaryAccount,
  purgeKeptSummaries,
  refuseRelayOnlyComputers,
} from "../goat-bot/keptPerComputerStore";
import { removeCloudEnvironments } from "./cloud-drafts";
import { clearConnectOnboardingRequest, requestConnectOnboarding } from "./connectOnboarding";
import { resolveRelayClerkTokenOptions } from "./publicConfig";

export interface CloudAuthClient extends CloudAccountSource {
  readonly session?: {
    readonly getToken: (options?: Record<string, unknown>) => Promise<string | null>;
  } | null;
}

function hasActiveKeptSummaryAccount(): boolean {
  const persistence = getKeptSummaryPersistence(appAtomRegistry);
  return persistence !== undefined && appAtomRegistry.get(persistence.accountAtom) !== null;
}

export function deactivateCloudRelayAccount(): void {
  if (hasActiveKeptSummaryAccount()) purgeKeptSummaries(appAtomRegistry);
  void observeKeptSummaryAccount(appAtomRegistry, null).catch(() =>
    console.warn("Could not clear the offline bot summary account."),
  );
  setAgentAwarenessRelayTokenProvider(null);
  setManagedRelaySession(appAtomRegistry, null);
  // A cleanup that fails leaves relay-only computers listed; nothing read from them shows meanwhile.
  refuseRelayOnlyComputers(appAtomRegistry);
}

export function activateCloudRelayAccount(
  accountId: string,
  tokenProvider: () => Promise<string | null>,
): void {
  setAgentAwarenessRelayTokenProvider(tokenProvider, accountId);
  setManagedRelaySession(appAtomRegistry, {
    accountId,
    readClerkToken: tokenProvider,
  });
}

function clerkTokenReader(clerk: CloudAuthClient): () => Promise<string | null> {
  return async () =>
    clerk.session ? await clerk.session.getToken(resolveRelayClerkTokenOptions()) : null;
}

const cleanUpCloudAccount = async (
  clerk: CloudAuthClient,
  accountId: string | null,
  wasActive: boolean,
) => {
  const removal = await runAtomCommand(appAtomRegistry, removeCloudEnvironments, accountId, {
    reportFailure: false,
    reportDefect: false,
  });
  if (removal._tag !== "Success") throw squashAtomCommandFailure(removal);
  const results = await Promise.all([
    settleAsyncResult(() =>
      runtime.runPromiseExit(
        ManagedRelay.ManagedRelayClient.pipe(Effect.flatMap((client) => client.resetTokenCache)),
      ),
    ),
    ...(wasActive
      ? [
          settleAsyncResult(() =>
            runtime.runPromiseExit(
              unregisterAgentAwarenessDeviceForCurrentUser(clerkTokenReader(clerk)),
            ),
          ),
        ]
      : []),
  ]);
  for (const result of results) {
    reportAtomCommandResult(result, { label: "cloud account cleanup" });
  }
};

export const cloudAccountService = createCloudAccountService<CloudAuthClient>({
  deactivate: deactivateCloudRelayAccount,
  // Detaching is not a sign-out: the user is usually still signed in, so keep
  // lock-screen activities and the persisted registration for the next attach.
  detach: () => {
    releaseAgentAwarenessRelayTokenProvider();
    setManagedRelaySession(appAtomRegistry, null);
  },
  // A not-yet-presented onboarding request belongs to the account that left.
  onSignOutTransition: () => {
    clearDisplayData();
    clearConnectOnboardingRequest();
    if (!hasActiveKeptSummaryAccount()) purgeKeptSummaries(appAtomRegistry);
  },
  cleanUp: ({ source, accountId, wasActive }) => cleanUpCloudAccount(source, accountId, wasActive),
  prepare: async ({ source, accountId, isCurrent }) => {
    const storedAccount = await getComposerCloudAccountId();
    if (storedAccount !== null && storedAccount !== accountId) {
      await cleanUpCloudAccount(source, storedAccount, false);
    }
    if (!isCurrent()) return;
    await restoreCloudComposerDrafts(accountId);
    if (isCurrent())
      await observeKeptSummaryAccount(appAtomRegistry, accountId).catch(() =>
        console.warn("Could not update the offline bot summary account."),
      );
  },
  activate: ({ source, accountId, isAccountTransition }) => {
    activateCloudRelayAccount(accountId, clerkTokenReader(source));
    // Issued after cleanup so the sheet never lists the previous account's environments.
    if (isAccountTransition) requestConnectOnboarding(accountId);
  },
});

export async function restoreConnectKeyAccess(): Promise<void> {
  const session = appAtomRegistry.get(managedRelaySessionAtom);
  if (!session) throw new Error("Sign in with MFA before restoring Connect access.");
  await readmitConnectKey({
    accountId: session.accountId,
    currentAccountId: () => appAtomRegistry.get(managedRelaySessionAtom)?.accountId ?? null,
    invalidate: async () => {
      invalidateManagedRelaySessionToken(appAtomRegistry);
      await runtime.runPromise(
        ManagedRelay.ManagedRelayClient.pipe(Effect.flatMap((client) => client.resetTokenCache)),
      );
    },
    readmit: async () => {
      await runtime.runPromise(
        Effect.gen(function* () {
          const clerkToken = yield* session.readClerkToken();
          if (!clerkToken || appAtomRegistry.get(managedRelaySessionAtom) !== session)
            throw new Error("Connect account changed. Sign in again.");
          const client = yield* ManagedRelay.ManagedRelayClient;
          yield* client.requestKeyReadmission({ accountId: session.accountId, clerkToken });
        }),
      );
    },
  });
}
