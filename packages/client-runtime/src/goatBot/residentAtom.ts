import * as Option from "effect/Option";
import type { Atom, AtomRegistry } from "effect/reactivity";

const RELEASE_CHECK_MS = 5_000;
const peekListeners = new WeakMap<AtomRegistry.Node<unknown>, number>();

function observedByOthers(node: AtomRegistry.Node<unknown>): boolean {
  return node.listeners.size - (peekListeners.get(node) ?? 0) + node.children.size > 0;
}

function residentNode<A>(registry: AtomRegistry.AtomRegistry, atom: Atom.Atom<A>) {
  const node = registry.getNodes().get(atom) as AtomRegistry.Node<A> | undefined;
  return node !== undefined && observedByOthers(node) ? node : null;
}

/** The value of an atom another view keeps loaded, or null. Never creates or loads the atom. */
export function residentAtomValue<A>(
  registry: AtomRegistry.AtomRegistry,
  atom: Atom.Atom<A>,
): A | null {
  const node = residentNode(registry, atom);
  return node === null ? null : Option.getOrNull(node.valueOption());
}

/**
 * Hears changes to an atom only while another view keeps it loaded. Listening alone would keep the
 * stream open after that view leaves, so the listener lets go within RELEASE_CHECK_MS of the last
 * other observer leaving.
 */
export function observeResidentAtom<A>(
  registry: AtomRegistry.AtomRegistry,
  atom: Atom.Atom<A>,
  onChange: () => void,
): () => void {
  const node = residentNode(registry, atom);
  if (node === null) return () => {};
  let remove: (() => void) | null = null;
  let timer: ReturnType<typeof setInterval> | undefined;
  const release = () => {
    if (remove === null) return;
    clearInterval(timer);
    remove();
    remove = null;
    const count = (peekListeners.get(node) ?? 1) - 1;
    if (count > 0) peekListeners.set(node, count);
    else peekListeners.delete(node);
    if (node.canBeRemoved) registry.scheduleNodeRemoval(node);
  };
  const check = () => {
    if (observedByOthers(node)) return false;
    release();
    onChange();
    return true;
  };
  remove = node.subscribe(() => {
    if (!check()) onChange();
  });
  peekListeners.set(node, (peekListeners.get(node) ?? 0) + 1);
  // @effect-diagnostics-next-line globalTimers:off - React subscriptions run outside an Effect runtime.
  timer = setInterval(check, RELEASE_CHECK_MS);
  return release;
}
