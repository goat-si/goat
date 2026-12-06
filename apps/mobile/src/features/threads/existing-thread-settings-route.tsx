import { createContext, use, useState, type ReactNode } from "react";
import type { ThreadSettingsSessionProps } from "./thread-settings-session";

export type ExistingThreadSettingsRouteSession = ThreadSettingsSessionProps & { readonly ownerId: string };
type ContextValue = {
  readonly session: ExistingThreadSettingsRouteSession | null;
  readonly present: (session: ExistingThreadSettingsRouteSession) => void;
  readonly clear: (ownerId: string) => void;
};
const Context = createContext<ContextValue | null>(null);

export function ExistingThreadSettingsRouteProvider(props: { readonly children: ReactNode }) {
  const [session, setSession] = useState<ExistingThreadSettingsRouteSession | null>(null);
  return <Context.Provider value={{ session, present: setSession, clear: (ownerId) => setSession((current) => current?.ownerId === ownerId ? null : current) }}>{props.children}</Context.Provider>;
}

export function useExistingThreadSettingsRoutePresentation() {
  const value = use(Context);
  if (!value) throw new Error("useExistingThreadSettingsRoutePresentation must be used inside ExistingThreadSettingsRouteProvider.");
  return value;
}
