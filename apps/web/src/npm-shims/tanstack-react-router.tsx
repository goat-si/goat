// Lifted v1 components use TanStack Router APIs. The GOAT 2 frame supplies location and navigation.
import { useSyncExternalStore, type AnchorHTMLAttributes, type ReactNode } from "react";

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
  /** Expand v1 path parameters before handing the route to the frame. */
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

/** Match TanStack's default hash scrolling. A lazy page can mount its target several frames after navigation. */
function scrollToHash(options: NavigateOptions): void {
  const hash = options.hash?.replace(/^#/, "");
  if (!hash || options.hashScrollIntoView === false || typeof document === "undefined") return;
  let frames = 300;
  const tick = () => {
    const target = document.getElementById(hash);
    if (target) target.scrollIntoView({ block: "start" });
    else if (--frames > 0) requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
}

/** v1's router register interface; lifted files augment it (lib/sentFromNavigation.ts). */
export interface Register {}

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

/** Match v1 outside a router. The GOAT 2 frame never sets history.location.state.sentFrom. */
export function useRouter(_options?: { readonly warn?: boolean }): {
  readonly history: { readonly subscribe: (onChange: () => void) => () => void; readonly location: { readonly state: HistoryState } };
} | null {
  return null;
}
