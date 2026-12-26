// Interface words for the app's basic modules (components/ui, lib, hooks). They sit below the catalogs (i18n/) in the layer
// order of scripts/frontend-layers.json and may not import them, so i18n/index.ts plugs itself in here when it loads,
// which is before the first render. Everything above uses webT and useWebT directly.
import { useSyncExternalStore } from "react";

/** i18n/index.ts fills in the catalog's keys, so a wrong key is a type error here too. */
// oxlint-disable-next-line typescript/no-empty-object-type -- filled by declaration merging in i18n/index.ts
export interface UiTextKeys {}
export type UiTextKey = UiTextKeys extends { readonly key: infer Key extends string } ? Key : string;
type UiTextVars = Readonly<Record<string, string | number>>;

export interface UiTextSource {
  readonly text: (key: UiTextKey, vars?: UiTextVars, locale?: string) => string;
  readonly locale: () => string;
  readonly subscribe: (listener: () => void) => () => void;
}

let source: UiTextSource = { text: (key) => key, locale: () => "en", subscribe: () => () => {} };

export function provideUiText(next: UiTextSource): void {
  source = next;
}

/** A catalog text in the current language, or in `locale`, for messages made outside a render. */
export function uiText(key: UiTextKey, vars?: UiTextVars, locale?: string): string {
  return source.text(key, vars, locale);
}

export function uiTextLocale(): string {
  return source.locale();
}

/** The same for a component: it renders again when the language changes. */
export function useUiText(): (key: UiTextKey, vars?: UiTextVars) => string {
  const locale = useSyncExternalStore((listener) => source.subscribe(listener), () => source.locale(), () => "en");
  return (key, vars) => source.text(key, vars, locale);
}
