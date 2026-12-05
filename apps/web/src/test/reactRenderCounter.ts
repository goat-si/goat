// Counts React component renders per commit by component name, the way React DevTools' "highlight updates" decides
// what rendered (react-devtools-shared renderer.js updateFiberRecursively / didFiberRender): a fiber with no alternate
// mounted; an updated function or class fiber rendered when it carries PerformedWork; a subtree whose child pointer
// did not change was bailed out and is not visited. Import this module before anything that loads react-dom: React
// reads __REACT_DEVTOOLS_GLOBAL_HOOK__ once, when its renderer module is evaluated.

interface Fiber {
  readonly tag: number;
  readonly type: unknown;
  readonly flags: number;
  readonly child: Fiber | null;
  readonly sibling: Fiber | null;
  readonly alternate: Fiber | null;
  readonly memoizedState: unknown;
  readonly memoizedProps: unknown;
  readonly dependencies: { readonly firstContext: ContextDependency | null } | null;
}
interface ContextDependency { readonly context: { readonly displayName?: string }; readonly memoizedValue: unknown; readonly next: ContextDependency | null }
interface Hook { readonly memoizedState: unknown; readonly queue: { readonly getSnapshot?: unknown; readonly lastRenderedReducer?: unknown } | null; readonly next: Hook | null }
interface FiberRoot { readonly current: Fiber }

const PERFORMED_WORK = 0b1;
// FunctionComponent, ClassComponent, ForwardRef, MemoComponent, SimpleMemoComponent (ReactWorkTags.js).
const COMPONENT_TAGS = new Set([0, 1, 11, 14, 15]);

let counts = new Map<string, number>();
let origins = new Map<string, number>();
let causes: string[] = [];
let diagnose = false;
let watchedProps = new Set<string>();
let commits = 0;

function nameOf(type: unknown): string {
  if (typeof type === "function") return (type as { displayName?: string }).displayName ?? (type.name || "Anonymous");
  if (type !== null && typeof type === "object") {
    const t = type as { displayName?: string; render?: unknown; type?: unknown };
    if (t.displayName) return t.displayName;
    if (t.render !== undefined) return nameOf(t.render);
    if (t.type !== undefined) return nameOf(t.type);
  }
  return "Anonymous";
}

// parentRendered: whether the nearest component above rendered in this commit. A component that renders under one
// that did not is where an update started (its own state or a store subscription): an origin.
function visit(next: Fiber, prev: Fiber | null, parentRendered: boolean): void {
  let rendered = parentRendered;
  if (COMPONENT_TAGS.has(next.tag)) {
    rendered = prev === null || (next.flags & PERFORMED_WORK) === PERFORMED_WORK;
    if (rendered) {
      const name = nameOf(next.type);
      counts.set(name, (counts.get(name) ?? 0) + 1);
      if (!parentRendered) {
        origins.set(name, (origins.get(name) ?? 0) + 1);
        if (diagnose && prev !== null) causes.push("c" + commits + " " + name + ": " + causeOf(next, prev));
      } else if (diagnose && prev !== null && watchedProps.has(name)) {
        causes.push("c" + commits + " " + name + " props: " + changedProps(next.memoizedProps, prev.memoizedProps));
      }
    }
  }
  if (prev !== null && next.child === prev.child) return;
  for (let child = next.child; child !== null; child = child.sibling) visit(child, prev === null ? null : child.alternate, rendered);
}

const hook = {
  supportsFiber: true,
  isDisabled: false,
  renderers: new Map<number, unknown>(),
  inject(renderer: unknown): number { const id = hook.renderers.size + 1; hook.renderers.set(id, renderer); return id; },
  checkDCE(): void {},
  onScheduleFiberRoot(): void {},
  onCommitFiberUnmount(): void {},
  onPostCommitFiberRoot(): void {},
  onCommitFiberRoot(_id: number, root: FiberRoot): void {
    commits++;
    visit(root.current, root.current.alternate, false);
  },
};

const globalScope = globalThis as unknown as { __REACT_DEVTOOLS_GLOBAL_HOOK__?: unknown };
if (globalScope.__REACT_DEVTOOLS_GLOBAL_HOOK__ !== undefined) throw new Error("reactRenderCounter: a DevTools hook is already installed");
globalScope.__REACT_DEVTOOLS_GLOBAL_HOOK__ = hook;

export interface RenderCounts {
  /** Commits React made since the last reset. */
  readonly commits: number;
  /** Component renders since the last reset, summed over every component. */
  readonly total: number;
  /** Renders per component name. */
  readonly byName: ReadonlyMap<string, number>;
  /** Components that rendered while the component above them did not (where each update started), per name. */
  readonly origins: ReadonlyMap<string, number>;
  /** With setRenderDiagnosis(true): per origin, the commit and the hooks or contexts that changed. */
  readonly causes: ReadonlyArray<string>;
}

/** Records why origins rendered; for the named components also which props changed when their parent re-rendered. */
export function setRenderDiagnosis(on: boolean, propsOf: ReadonlyArray<string> = []): void { diagnose = on; watchedProps = new Set(propsOf); }

export function resetRenderCounts(): void {
  counts = new Map();
  origins = new Map();
  causes = [];
  commits = 0;
}

export function readRenderCounts(): RenderCounts {
  let total = 0;
  for (const n of counts.values()) total += n;
  return { commits, total, byName: new Map(counts), origins: new Map(origins), causes: [...causes] };
}

/** The busiest components, for a failure message or a measurement log. */
export function topRenders(result: RenderCounts, limit = 12, of: "byName" | "origins" = "byName"): string {
  return [...result[of]].sort((a, b) => b[1] - a[1]).slice(0, limit).map(([name, n]) => name + "=" + n).join(" ");
}
function summary(value: unknown): string {
  if (value === null || typeof value !== "object") return JSON.stringify(value)?.slice(0, 40) ?? String(value);
  if (Array.isArray(value)) return "array(" + value.length + ")";
  return "{" + Object.keys(value).slice(0, 6).join(",") + "}";
}

/** Why an origin rendered: the store, state and context hooks whose value changed (effects and memos are results). */
function causeOf(next: Fiber, prev: Fiber): string {
  const out: string[] = [];
  if (next.tag !== 1) {
    let a = next.memoizedState as Hook | null;
    let b = prev.memoizedState as Hook | null;
    for (let i = 0; a !== null && b !== null && typeof a === "object" && "next" in a; i++, a = a.next, b = b.next) {
      if (Object.is(a.memoizedState, b.memoizedState) || a.queue === null || typeof a.queue !== "object") continue;
      if (typeof a.queue.getSnapshot === "function") out.push("store#" + i + "=" + summary(a.memoizedState));
      else if (typeof a.queue.lastRenderedReducer === "function") out.push("state#" + i + "=" + summary(a.memoizedState));
    }
  }
  let c = next.dependencies?.firstContext ?? null;
  let d = prev.dependencies?.firstContext ?? null;
  for (; c !== null; c = c.next, d = d?.next ?? null) {
    if (d === null || !Object.is(c.memoizedValue, d.memoizedValue)) out.push("context:" + (c.context.displayName ?? "?"));
  }
  return out.join(" ") || "?";
}

function changedProps(next: unknown, prev: unknown): string {
  if (next === null || prev === null || typeof next !== "object" || typeof prev !== "object") return "?";
  const a = next as Record<string, unknown>;
  const b = prev as Record<string, unknown>;
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  return [...keys].filter((k) => !Object.is(a[k], b[k])).join(",") || "(none: own state or context)";
}

