/**
 * Runs `run` and says how many milliseconds of CPU this process spent on it. Tests that bound the work of one synchronous
 * call use this: the wall clock also counts the time a loaded machine gives to other processes. Every thread of the
 * process counts (garbage collection too), so the figure is never below the call's own work.
 */
export function measureCpu<T>(run: () => T): { readonly result: T; readonly cpuMs: number } {
  const before = process.cpuUsage();
  const result = run();
  const used = process.cpuUsage(before);
  return { result, cpuMs: (used.user + used.system) / 1_000 };
}
