// The thread cards as an open "@" menu reads them: at once when it opens, then at most four times a second. A running
// thread publishes its card many times a second, and each publication rendered the whole composer and ranked the list again.
import type { ThreadCard } from "@goat2/contracts-rs";

export const MENU_CARDS_INTERVAL_MS = 250;

type Cards = Readonly<Record<string, ThreadCard>>;

export interface MenuCardsSource {
  readonly subscribe: (listener: () => void) => () => void;
  readonly getSnapshot: () => Cards;
}

export function createMenuCardsSource(subscribe: (listener: () => void) => () => void, read: () => Cards): MenuCardsSource {
  let shown: Cards | null = null;
  return {
    subscribe: (listener) => {
      shown = read();
      let timer: ReturnType<typeof setTimeout> | null = null;
      const stop = subscribe(() => {
        if (timer !== null || read() === shown) return;
        timer = setTimeout(() => {
          timer = null;
          shown = read();
          listener();
        }, MENU_CARDS_INTERVAL_MS);
      });
      return () => {
        stop();
        if (timer !== null) clearTimeout(timer);
        shown = null;
      };
    },
    getSnapshot: () => shown ?? read(),
  };
}
