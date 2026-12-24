/** compute, remembering its last result: the same arguments (each compared with Object.is) return the same result.
 * Held in React state (useState(() => cacheLast(build))) it gives a component one result per set of inputs. That is for
 * what React Compiler does not keep by itself: an object with state or a subscription of its own, or a value that
 * reaches calls past later hooks. */
export function cacheLast<Args extends unknown[], Result>(compute: (...args: Args) => Result): (...args: Args) => Result {
  let previous: Args | undefined;
  let result: Result;
  return (...args) => {
    if (!previous || args.some((value, index) => !Object.is(value, previous?.[index]))) {
      result = compute(...args);
      previous = args;
    }
    return result;
  };
}
