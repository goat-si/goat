// Without I, l, O, 0 and 1, which look alike when a person has to type the value.
const PLAIN = ["ABCDEFGHJKLMNPQRSTUVWXYZ", "abcdefghijkmnopqrstuvwxyz", "23456789"] as const;
const SYMBOLS = "!@#$%^&*-_=+?";

/** One of `count` numbers, each equally likely: a byte above the last whole multiple is drawn again. */
function randomBelow(count: number): number {
  const limit = 256 - (256 % count);
  for (;;) {
    const [byte = limit] = crypto.getRandomValues(new Uint8Array(1));
    if (byte < limit) return byte % count;
  }
}

/** A random value with at least one character of each kind. A value without one is drawn again as a whole. */
export function generateValue(length: number, withSymbols: boolean): string {
  const kinds: readonly string[] = withSymbols ? [...PLAIN, SYMBOLS] : PLAIN;
  const alphabet = kinds.join("");
  let value: string;
  do value = Array.from({ length }, () => alphabet[randomBelow(alphabet.length)]).join("");
  while (!kinds.every((kind) => [...value].some((char) => kind.includes(char))));
  return value;
}
