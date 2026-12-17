import * as Dialog from "../../components/ui/Dialog";
import { sessionHasLegacyPermissions } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { AppState, Platform } from "react-native";
import { nativeSecretStore } from "../../persistence/namespaced-secure-store";

import { whenProtectedDataAvailable } from "../../lib/protectedData";
import { appAtomRegistry } from "../../state/atom-registry";
import { projectEnvironmentPresentation } from "../../state/environments";
import { environmentPresentations } from "../../state/presentation";
import { environmentSession } from "../../state/session";

const storageKey = "goat.permission-update.v1";

const EMPTY_LEGACY_ENVIRONMENTS: ReadonlyArray<
  ReturnType<typeof projectEnvironmentPresentation>
> = Object.freeze([]);
let previousLegacyEnvironments = EMPTY_LEGACY_ENVIRONMENTS;

const legacyPermissionEnvironmentsAtom = Atom.make((get) => {
  const next = [...get(environmentPresentations.presentationsAtom).entries()].flatMap(
    ([environmentId, presentation]) => {
      const session = get(environmentSession.sessionStateAtom(environmentId));
      return session._tag === "Success" &&
        !session.waiting &&
        sessionHasLegacyPermissions(session.value)
        ? [projectEnvironmentPresentation(environmentId, presentation)]
        : [];
    },
  );
  if (next.length === 0) {
    previousLegacyEnvironments = EMPTY_LEGACY_ENVIRONMENTS;
    return previousLegacyEnvironments;
  }
  if (
    previousLegacyEnvironments.length === next.length &&
    next.every(
      (env, i) =>
        previousLegacyEnvironments[i]?.environmentId === env.environmentId &&
        previousLegacyEnvironments[i]?.label === env.label,
    )
  ) {
    return previousLegacyEnvironments;
  }
  previousLegacyEnvironments = next;
  return next;
}).pipe(Atom.withLabel("mobile:legacy-permission-environments"));

async function loadDismissedEnvironmentIds(
  shouldSkipRead: () => boolean,
): Promise<Set<string> | null> {
  try {
    await whenProtectedDataAvailable();
    if (shouldSkipRead()) return null;
    const raw = await nativeSecretStore.getItemAsync(storageKey);
    const value: unknown = raw === null ? [] : JSON.parse(raw);
    return new Set(
      Array.isArray(value) ? value.filter((id): id is string => typeof id === "string") : [],
    );
  } catch {
    return new Set();
  }
}

/**
 * Tells the user, once per environment, that a paired session still carries
 * the legacy permission set. App-lifetime; presents one dialog at a time.
 */
export function installPermissionUpdateNotice(): () => void {
  let dismissed: Set<string> | null = null;
  let loadingDismissed = false;
  let activation: ReturnType<typeof AppState.addEventListener> | undefined;
  const shownThisLaunch = new Set<string>();
  let showing = false;
  let disposed = false;

  const hasCandidateTarget = () =>
    appAtomRegistry
      .get(legacyPermissionEnvironmentsAtom)
      .some(({ environmentId }) => !shownThisLaunch.has(environmentId));

  // The startup protection promise can already be resolved when iOS locks again.
  // Only a notice with a real subject needs a one-shot activation listener.
  const waitForActivation = () => {
    if (Platform.OS !== "ios" || AppState.currentState === "active") return false;
    activation ??= AppState.addEventListener("change", (state) => {
      if (state !== "active") return;
      activation?.remove();
      activation = undefined;
      presentNext();
    });
    return true;
  };

  const ensureDismissedLoaded = () => {
    if (disposed || dismissed !== null || loadingDismissed || !hasCandidateTarget()) {
      return;
    }
    loadingDismissed = true;
    void loadDismissedEnvironmentIds(() => disposed || !hasCandidateTarget() || waitForActivation()).then((ids) => {
      loadingDismissed = false;
      if (disposed || activation || (hasCandidateTarget() && waitForActivation())) return;
      if (ids !== null) {
        dismissed = ids;
      }
      presentNext();
    });
  };

  const presentNext = () => {
    if (disposed || showing || activation) return;
    if (dismissed === null) {
      ensureDismissedLoaded();
      return;
    }
    const known = dismissed;
    const environment = appAtomRegistry
      .get(legacyPermissionEnvironmentsAtom)
      .find(
        ({ environmentId }) => !known.has(environmentId) && !shownThisLaunch.has(environmentId),
      );
    if (!environment || waitForActivation()) return;
    showing = true;
    shownThisLaunch.add(environment.environmentId);
    const dismiss = () => {
      known.add(environment.environmentId);
      showing = false;
      void nativeSecretStore.setItemAsync(storageKey, JSON.stringify([...known])).catch(() => {});
      presentNext();
    };
    Dialog.alert(
      `Permissions have changed for ${environment.label}`,
      "This connection still uses the old permissions, so some actions may no longer be available. Pair again using a new link with the permissions you need.",
      [{ text: "Got it", onPress: dismiss }],
      { cancelable: false },
    );
  };

  const unsubscribe = appAtomRegistry.subscribe(legacyPermissionEnvironmentsAtom, presentNext, {
    immediate: true,
  });
  return () => {
    disposed = true;
    activation?.remove();
    unsubscribe();
  };
}
