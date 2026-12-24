// Reads a `cargo kani --output-format terse` log. Kani fails on a false assertion, but not on a `kani::cover!` line that no
// input reaches. Such a proof may hold only because it checks nothing, so it counts as a failure here.
export interface KaniSources {
  /** Every `#[kani::proof]` function name. */
  readonly harnesses: readonly string[];
  readonly covers: number;
}

export function kaniSources(files: readonly string[]): KaniSources {
  const text = files.join("\n");
  return {
    harnesses: [...text.matchAll(/#\[kani::proof\]\s*(?:#\[[^\]]*\]\s*)*fn\s+(\w+)/g)].map((match) => match[1] ?? ""),
    covers: [...text.matchAll(/^\s*kani::cover!\(/gm)].length,
  };
}

/** What is wrong with the run; empty when every harness ran, held and reached all its cover lines. */
export function kaniProblems(log: string, sources: KaniSources): readonly string[] {
  const problems: string[] = [];
  const ran = new Set([...log.matchAll(/Checking harness \S*?(\w+)\.\.\./g)].map((match) => match[1]));
  for (const name of sources.harnesses) if (!ran.has(name)) problems.push(`${name} did not run`);
  if (ran.size !== sources.harnesses.length) {
    problems.push(`${ran.size} harnesses ran, the sources have ${sources.harnesses.length}`);
  }
  const total = /Complete - (\d+) successfully verified harnesses, (\d+) failures, (\d+) total/.exec(log);
  if (total === null) problems.push("the run did not finish");
  else if (total[2] !== "0" || Number(total[1]) !== sources.harnesses.length) problems.push(total[0]);
  let covers = 0;
  for (const [, reached, all] of log.matchAll(/\*\* (\d+) of (\d+) cover properties satisfied/g)) {
    covers += Number(all);
    if (reached !== all) problems.push(`only ${reached} of ${all} cover lines of one harness were reached`);
  }
  if (covers !== sources.covers) problems.push(`${covers} cover lines were checked, the sources have ${sources.covers}`);
  return problems;
}
