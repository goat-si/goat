import "./intl-polyfills";
import { resolveLocaleSelection } from "@goat2/client/locales";
import { useAtomValue } from "@effect/atom-react";
import { AsyncResult, Atom } from "effect/reactivity";
import { GTProvider, initializeGT, useGT as useGTBase, useLocale } from "gt-react-native";
import { createContext, use, useDeferredValue, useEffect, useMemo, useState, type ReactNode } from "react";
import { Platform, TurboModuleRegistry, View, type TurboModule } from "react-native";

import { readBootPreferencesMirrorSync } from "../persistence/boot-preferences-cache";
import * as PreferencesState from "../state/preferences";
import { loadLocaleTranslations } from "./localeCatalogs";
import { DEFAULT_LOCALE, SUPPORTED_LOCALES } from "./locales";
import {
  finishTranslation,
  FormattingLocaleContext,
  SafeGTContext,
  useFormattingLocale,
  useSafeGT,
  type SafeGTFn,
} from "./safeGT";

// Screens import GT from here so the polyfills above always load first.
export { useGTBase as useGT, useFormattingLocale, useSafeGT, type SafeGTFn };

const MAX_LOCALE_SYNC_ATTEMPTS = 20;
const LOCALE_SYNC_INITIAL_DELAY_MS = 16;
const LOCALE_SYNC_MAX_DELAY_MS = 250;

function localeSyncRetryDelayMs(attempt: number): number {
  return Math.min(LOCALE_SYNC_MAX_DELAY_MS, LOCALE_SYNC_INITIAL_DELAY_MS * 2 ** Math.min(attempt, 4));
}

function SafeGTBridge(props: {
  readonly expectedLocale: string;
  readonly syncAttempt: number;
  readonly onRetrySync: () => void;
  readonly children: ReactNode;
}) {
  const translate = useGTBase();
  const activeLocale = useLocale();
  const { expectedLocale, syncAttempt, onRetrySync } = props;
  // On iOS New Architecture, GtReactNative.nativeStoreSet is a void (async) TurboModule call
  // while nativeStoreGet is synchronous. NativeGTProvider writes the new locale and immediately
  // reads nativeStoreGet on the same tick, getting the previous locale until the next render.
  // Trigger a bounded exponential-backoff re-render once the async write settles so locale switches apply live.
  useEffect(() => {
    if (activeLocale === expectedLocale || syncAttempt >= MAX_LOCALE_SYNC_ATTEMPTS) return;
    const timer = setTimeout(onRetrySync, localeSyncRetryDelayMs(syncAttempt));
    return () => clearTimeout(timer);
  }, [activeLocale, expectedLocale, syncAttempt, onRetrySync]);
  return (
    <SafeGTContext
      value={(source, options) => finishTranslation(String(translate(source, options as never)), options)}
    >
      {props.children}
    </SafeGTContext>
  );
}

initializeGT({
  defaultLocale: DEFAULT_LOCALE,
  locales: [...SUPPORTED_LOCALES],
  loadTranslations: loadLocaleTranslations,
});

// Read the device languages from gt-react-native's own native module: GT's getLocale() prefers
// the last locale passed to GTProvider, which it persists, so it can't express "system".
function readSystemLocales(): ReadonlyArray<string> {
  try {
    const locales =
      TurboModuleRegistry.get<{ getNativeLocales(): string[] } & TurboModule>(
        "GtReactNative",
      )?.getNativeLocales() ?? [];
    // On iOS the first entry is NSLocale.currentLocale, whose language is the app's bundle
    // localization (English only), not the user's; preferredLanguages follow it.
    return Platform.OS === "ios" ? locales.slice(1) : locales;
  } catch {
    return [];
  }
}

const FALLBACK_CONFIRMED_ATOM = Atom.make<boolean | null>(null);

export function useLanguagePreference(): string {
  const preferences = useAtomValue(PreferencesState.mobilePreferencesAtom);
  const confirmedAtom = Object.hasOwn(PreferencesState, "mobilePreferencesConfirmedAtom")
    ? PreferencesState.mobilePreferencesConfirmedAtom
    : FALLBACK_CONFIRMED_ATOM;
  const confirmedFlag = useAtomValue(confirmedAtom);
  const confirmed = confirmedFlag === null ? AsyncResult.isSuccess(preferences) : confirmedFlag;
  if (AsyncResult.isSuccess(preferences) && confirmed) {
    return preferences.value.language ?? DEFAULT_LOCALE;
  }
  return (
    readBootPreferencesMirrorSync()?.language ??
    (AsyncResult.isSuccess(preferences) ? preferences.value.language : undefined) ??
    DEFAULT_LOCALE
  );
}

/** Translates the app into the saved language; "system" follows the device. Mounted once in AppProviders. */
export function I18nProvider(props: { readonly children: ReactNode }) {
  const { catalogLocale, formattingLocale } = resolveLocaleSelection(
    useLanguagePreference(),
    readSystemLocales(),
    SUPPORTED_LOCALES,
    DEFAULT_LOCALE,
  );
  // GT suspends while a locale's catalog loads. Deferring the switch keeps the current language
  // on screen until then, instead of GT's full-screen spinner.
  const selection = useDeferredValue(
    useMemo(() => ({ catalogLocale, formattingLocale }), [catalogLocale, formattingLocale]),
  );
  const [localeSync, setLocaleSync] = useState({ locale: selection.catalogLocale, attempt: 0 });
  if (localeSync.locale !== selection.catalogLocale) {
    setLocaleSync({ locale: selection.catalogLocale, attempt: 0 });
  }
  const syncAttempt = localeSync.locale === selection.catalogLocale ? localeSync.attempt : 0;
  const retrySync = () => {
    setLocaleSync((current) => ({
      locale: selection.catalogLocale,
      attempt: current.locale === selection.catalogLocale ? current.attempt + 1 : 1,
    }));
  };
  return (
    <GTProvider locale={selection.catalogLocale} fallback={<View className="flex-1 bg-screen" />}>
      <SafeGTBridge
        expectedLocale={selection.catalogLocale}
        syncAttempt={syncAttempt}
        onRetrySync={retrySync}
      >
        <FormattingLocaleContext value={selection.formattingLocale}>
          {props.children}
        </FormattingLocaleContext>
      </SafeGTBridge>
    </GTProvider>
  );
}
