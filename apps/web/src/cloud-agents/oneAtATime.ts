/** Runs one step at a time. A step that comes while another one runs is turned away, also when it comes before a button is drawn as off.
 * The answer says whether the step ran. */
export function oneAtATime(): (step: () => Promise<unknown>) => Promise<boolean> {
  let running = false;
  return async (step) => {
    if (running) return false;
    running = true;
    try {
      await step();
      return true;
    } finally {
      running = false;
    }
  };
}
