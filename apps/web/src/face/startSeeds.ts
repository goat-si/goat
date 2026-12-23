// The engine knows nothing of the time before it starts, so with one seed a bot would flip again whenever its face starts
// anew: when the page wakes, when it wins the slot back and when it scrolls into view.

/** The first 17 numbers that, as a seed, bring a working face no full turn for 8 s. startSeeds.test.ts finds them. */
export const START_SEEDS: readonly string[] = "27 41 44 63 73 84 115 119 125 140 180 185 186 187 190 221 233".split(" ");

let last = Math.floor(Math.random() * START_SEEDS.length);
/** Another order of moves for every start. */
export function nextStartSeed(): string {
  last = (last + 1) % START_SEEDS.length;
  return START_SEEDS[last] ?? "";
}
