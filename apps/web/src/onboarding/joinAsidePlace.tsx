// Where the join requests that were put aside wait: a small button in the title bar, left of the buttons there, in the flow
// of the bar so it covers nothing. Each title bar offers the place; the one mounted last has it.
import { useSyncExternalStore } from "react";

let places: ReadonlyArray<HTMLElement> = [];
const listeners = new Set<() => void>();

function change(next: ReadonlyArray<HTMLElement>): void {
  places = next;
  for (const listener of [...listeners]) listener();
}

function joinAsideRef(node: HTMLElement | null): (() => void) | undefined {
  if (node === null) return undefined;
  change([...places, node]);
  return () => change(places.filter((place) => place !== node));
}

/** The place itself. It takes no room while nothing waits. */
export function JoinAsidePlace() {
  return <span ref={joinAsideRef} data-join-aside-place="" style={{ display: "contents" }} />;
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

export const useJoinAsidePlace = (): HTMLElement | null => useSyncExternalStore(subscribe, () => places.at(-1) ?? null, () => null);

let following = false;

/** The focus goes with the cards into the button once. A page change that moves the button leaves the focus alone. */
export function followIntoAside(): void {
  following = true;
}

export function joinAsideButtonRef(button: HTMLButtonElement | null): void {
  if (button === null || !following) return;
  following = false;
  button.focus();
}
