import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";

import * as MobilePreferences from "../persistence/mobile-preferences";
import * as Runtime from "../lib/runtime";

interface OptimisticPreferences {
  readonly values: Partial<MobilePreferences.Preferences>;
  readonly versions: Partial<Record<keyof MobilePreferences.Preferences, number>>;
}

// useAtomSet treats bare functions as AsyncResult updates; wrap preference transforms in payloads.
type PreferencesUpdate =
  | Partial<MobilePreferences.Preferences>
  | {
      readonly transform: (
        current: MobilePreferences.Preferences,
      ) => Partial<MobilePreferences.Preferences>;
    };

/** Keep optimistic patches separate so hydration cannot overwrite pending writes. */
export function createMobilePreferencesState(
  runtime: Atom.AtomRuntime<MobilePreferences.MobilePreferencesStore>,
) {
  const storedPreferencesAtom = runtime
    .atom(
      MobilePreferences.MobilePreferencesStore.pipe(
        Effect.flatMap((store) =>
          store.loadWithStatus !== undefined
            ? store.loadWithStatus.pipe(
                Effect.map(({ preferences, authoritative }) => ({
                  preferences,
                  confirmed: authoritative,
                })),
              )
            : store.load.pipe(Effect.map((preferences) => ({ preferences, confirmed: true }))),
        ),
        Effect.catch((error) =>
          Effect.logWarning("Could not load mobile preferences.", error).pipe(
            Effect.as<{
              readonly preferences: MobilePreferences.Preferences;
              readonly confirmed: boolean;
            }>({ preferences: {}, confirmed: false }),
          ),
        ),
      ),
    )
    .pipe(Atom.keepAlive, Atom.withLabel("mobile:preferences:stored"));

  const optimisticPatchAtom = Atom.make<OptimisticPreferences>({ values: {}, versions: {} }).pipe(
    Atom.keepAlive,
    Atom.withLabel("mobile:preferences:optimistic-patch"),
  );
  const confirmedPreferencesAtom = Atom.make<MobilePreferences.Preferences>({}).pipe(
    Atom.keepAlive,
    Atom.withLabel("mobile:preferences:confirmed"),
  );
  const hasConfirmedSaveAtom = Atom.make(false).pipe(
    Atom.keepAlive,
    Atom.withLabel("mobile:preferences:confirmed-save"),
  );
  let nextPatchVersion = 0;

  const preferencesAtom = Atom.make((get) => {
    const stored = get(storedPreferencesAtom);
    const confirmed = get(confirmedPreferencesAtom);
    const optimistic = get(optimisticPatchAtom);
    return AsyncResult.map(stored, ({ preferences }) => ({
      ...preferences,
      ...confirmed,
      ...optimistic.values,
    }));
  }).pipe(Atom.keepAlive, Atom.withLabel("mobile:preferences"));

  const preferencesConfirmedAtom = Atom.make((get) => {
    if (get(hasConfirmedSaveAtom)) return true;
    const stored = get(storedPreferencesAtom);
    return AsyncResult.isSuccess(stored) && stored.value.confirmed;
  }).pipe(Atom.keepAlive, Atom.withLabel("mobile:preferences:load-confirmed"));

  const updatePreferencesAtom = runtime
    .fn(
      (update: PreferencesUpdate, get) => {
        const currentPreferences = get(preferencesAtom);
        const patch =
          "transform" in update
            ? update.transform(
                AsyncResult.isSuccess(currentPreferences) ? currentPreferences.value : {},
              )
            : update;
        const version = ++nextPatchVersion;
        const current = get(optimisticPatchAtom);
        const versions = { ...current.versions };
        for (const key of Object.keys(patch) as Array<keyof MobilePreferences.Preferences>) {
          versions[key] = version;
        }
        get.set(optimisticPatchAtom, {
          values: { ...current.values, ...patch },
          versions,
        });
        return MobilePreferences.MobilePreferencesStore.pipe(
          Effect.flatMap((store) =>
            "transform" in update ? store.update(update.transform) : store.savePatch(patch),
          ),
          Effect.tap((saved) =>
            Effect.sync(() => {
              get.set(confirmedPreferencesAtom, saved);
              get.set(hasConfirmedSaveAtom, true);
              const optimistic = get(optimisticPatchAtom);
              const values = { ...optimistic.values } as Record<string, unknown>;
              const currentVersions = { ...optimistic.versions } as Record<string, unknown>;
              for (const key of Object.keys(patch) as Array<keyof MobilePreferences.Preferences>) {
                if (optimistic.versions[key] === version) {
                  delete values[key];
                  delete currentVersions[key];
                }
              }
              get.set(optimisticPatchAtom, {
                values: values as Partial<MobilePreferences.Preferences>,
                versions: currentVersions as Partial<
                  Record<keyof MobilePreferences.Preferences, number>
                >,
              });
            }),
          ),
          Effect.tapError(() =>
            Effect.sync(() => {
              const optimistic = get(optimisticPatchAtom);
              const values = { ...optimistic.values } as Record<string, unknown>;
              const currentVersions = { ...optimistic.versions } as Record<string, unknown>;
              for (const key of Object.keys(patch) as Array<keyof MobilePreferences.Preferences>) {
                if (optimistic.versions[key] === version) {
                  delete values[key];
                  delete currentVersions[key];
                }
              }
              get.set(optimisticPatchAtom, {
                values: values as Partial<MobilePreferences.Preferences>,
                versions: currentVersions as Partial<
                  Record<keyof MobilePreferences.Preferences, number>
                >,
              });
            }),
          ),
        );
      },
      // Storage serializes shared-blob updates; keep concurrent invocations alive to prevent cross-field interruption.
      { concurrent: true },
    )
    .pipe(Atom.keepAlive, Atom.withLabel("mobile:preferences:update"));

  return { preferencesAtom, preferencesConfirmedAtom, updatePreferencesAtom } as const;
}

const mobilePreferencesRuntime = Atom.runtime(
  Object.hasOwn(Runtime, "bootLayer") ? Runtime.bootLayer : Runtime.layer,
);
export const mobilePreferencesState = createMobilePreferencesState(mobilePreferencesRuntime);

export const mobilePreferencesAtom = mobilePreferencesState.preferencesAtom;
export const mobilePreferencesConfirmedAtom = mobilePreferencesState.preferencesConfirmedAtom;
export const updateMobilePreferencesAtom = mobilePreferencesState.updatePreferencesAtom;

/**
 * What this device's local alerts show on the lock screen: "full" only after the person turned message previews on
 * here; anything else, including preferences that are still loading or failed to load, is "safe_generic".
 */
export function lockScreenPreviewOf(
  preferences: AsyncResult.AsyncResult<MobilePreferences.Preferences, unknown>,
): "safe_generic" | "full" {
  return AsyncResult.isSuccess(preferences) && preferences.value.goatBotLockScreenPreview === "full"
    ? "full"
    : "safe_generic";
}
