/** Deterministic short inputs for regex-equivalence tests. */
export function seededTextCases(
  seed: number,
  alphabet: ReadonlyArray<string>,
  count = 400,
): ReadonlyArray<string> {
  let state = seed >>> 0;
  const next = () => {
    state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
    return state;
  };
  return Array.from({ length: count }, () => {
    const length = next() % 65;
    const text: string[] = [];
    for (let index = 0; index < length; index += 1) {
      text.push(alphabet[next() % alphabet.length] ?? "");
    }
    return text.join("");
  });
}
