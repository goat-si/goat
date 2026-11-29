// GOAT 2 (new): a FIFO async lock standing in for v1's Effect Semaphore(1) / SynchronizedRef.modifyEffect
// (apps/desktop/src/preview/Manager.ts:340-418 @ 916b5ccc1b2). A free lock runs the work at once, in the
// caller's turn, as a free Effect semaphore does; waiters run in arrival order.
export class AsyncLock {
  #locked = false;
  readonly #waiters: Array<() => void> = [];

  get locked(): boolean {
    return this.#locked;
  }

  async run<A>(work: () => A | Promise<A>): Promise<A> {
    if (this.#locked) await new Promise<void>((resolve) => this.#waiters.push(resolve));
    else this.#locked = true;
    try {
      return await work();
    } finally {
      const next = this.#waiters.shift();
      if (next) next();
      else this.#locked = false;
    }
  }
}
