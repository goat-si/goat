// Seam for the npm module @tanstack/react-router, which lifted v1 files import (settingsLayout, ModelPickerProviderNotices, TimelineWorkEntryRow, lib/sentFromNavigation).
// GOAT 2 has its own navigation (apps/web/src/ui-state), so this module answers v1's two hooks: useLocation reads the
// location the GOAT 2 frame sets, and useNavigate hands v1 paths to the GOAT 2 frame (setGoat2Navigator).
import { useEffect, useSyncExternalStore, type AnchorHTMLAttributes, type ReactNode } from "react";

export interface HistoryState {}

export interface Goat2Location {
  readonly pathname: string;
  readonly hash: string;
  readonly search: Record<string, unknown>;
  readonly state: HistoryState & { readonly settingsTargetHighlight?: boolean };
}

export interface NavigateOptions {
  readonly to?: string;
  readonly hash?: string;
  readonly search?: Record<string, unknown> | ((prev: Record<string, unknown>) => Record<string, unknown>);
  readonly replace?: boolean;
  readonly state?: HistoryState;
  readonly hashScrollIntoView?: boolean;
  readonly resetScroll?: boolean;
  /** v1 route params (e.g. "/$environmentId/$threadId"), filled into the path before the GOAT 2 navigator sees it (G6). */
  readonly params?: Record<string, string>;
}

const withParams = (options: NavigateOptions): NavigateOptions => {
  if (!options.to || !options.params) return options;
  const params = options.params;
  return { ...options, to: options.to.replace(/\$([A-Za-z]+)/g, (whole, name: string) => params[name] ?? whole) };
};

let location: Goat2Location = { pathname: "/settings/providers", hash: "", search: {}, state: {} };
const listeners = new Set<() => void>();
let navigator: (options: NavigateOptions) => void = () => {};

/** The GOAT 2 frame tells v1 code where it is and how to move. */
export function setGoat2Location(next: Goat2Location): void {
  location = next;
  for (const listener of listeners) listener();
}

export function setGoat2Navigator(next: (options: NavigateOptions) => void): void {
  navigator = next;
}

export function useLocation<T = Goat2Location>(options?: { readonly select?: (location: Goat2Location) => T }): T {
  const current = useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => location,
  );
  return options?.select ? options.select(current) : (current as T);
}

export function useNavigate() {
  return (options: NavigateOptions) => {
    navigator(withParams(options));
    scrollToHash(options);
    return Promise.resolve();
  };
}

/** TanStack Router scrolls a navigation's hash target into view unless hashScrollIntoView is false (v1 relied on it, e.g.
 * CustomSnoozeDialog's "Edit snooze options" -> /settings/general#snooze-options). The GOAT 2 frame renders the target
 * after the navigation, so this waits a few frames (at most ~1 s) for the element, then scrolls it to the top. */
function scrollToHash(options: NavigateOptions): void {
  const hash = options.hash?.replace(/^#/, "");
  if (!hash || options.hashScrollIntoView === false || typeof document === "undefined") return;
  let frames = 60;
  const tick = () => {
    const target = document.getElementById(hash);
    if (target) target.scrollIntoView({ block: "start" });
    else if (--frames > 0) requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
}

/** v1 <Navigate>: navigates once when shown (lane F, gap G6: the inbox's targeted-handoff redirect). */
export function Navigate(props: NavigateOptions): null {
  useEffect(() => {
    navigator(withParams(props));
    scrollToHash(props);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- Navigate redirects once on mount like TanStack Router
  }, []);
  return null;
}

/** v1's router register interface; lifted files augment it (lib/sentFromNavigation.ts). */
export interface Register {}

/**
 * v1 <Link to="/$environmentId/$threadId" params>: the path is resolved with its params and handed to the GOAT 2
 * navigator, so a timeline "read thread" link opens the thread through the GOAT 2 frame (lane F). Markup and classes
 * are the ones the lifted row passes.
 */
export function Link(
  props: Omit<AnchorHTMLAttributes<HTMLAnchorElement>, "href"> & {
    readonly to: string;
    readonly params?: Record<string, string>;
    /** v1 route search (e.g. an automation link); GOAT 2 has no settings route for it, so it is not encoded. */
    readonly search?: Record<string, unknown>;
    readonly children?: ReactNode;
  },
) {
  const { to, params, onClick, children, search: _search, ...rest } = props;
  const path = to.replace(/\$([A-Za-z]+)/g, (whole, name: string) => params?.[name] ?? whole);
  return (
    <a
      {...rest}
      href={path}
      onClick={(event) => {
        onClick?.(event);
        if (event.defaultPrevented) return;
        event.preventDefault();
        navigator({ to: path });
      }}
    >
      {children}
    </a>
  );
}

/** v1 useRouter({ warn: false }) returns null outside a router; GOAT 2 has none (lane F wp7: useSentCallReveal reads
 * history.location.state.sentFrom, which GOAT 2 never sets). */
export function useRouter(_options?: { readonly warn?: boolean }): {
  readonly history: { readonly subscribe: (onChange: () => void) => () => void; readonly location: { readonly state: HistoryState } };
} | null {
  return null;
}
