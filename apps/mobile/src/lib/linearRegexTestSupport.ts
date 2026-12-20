export function seededTextCases(seed: number, alphabet: string, count = 400, maxLength = 96): string[] {
  let state = seed >>> 0;
  const random = () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 0x100000000;
  };
  const characters = Array.from(alphabet);
  const cases: string[] = [];
  for (let caseIndex = 0; caseIndex < count; caseIndex += 1) {
    const length = Math.floor(random() * (maxLength + 1));
    const text: string[] = [];
    for (let index = 0; index < length; index += 1) {
      text.push(characters[Math.floor(random() * characters.length)] ?? "");
    }
    cases.push(text.join(""));
  }
  return cases;
}

export function matchShapes(matches: Iterable<RegExpExecArray>): unknown[] {
  return Array.from(matches, (match) => ({
    index: match.index,
    text: match[0],
    captures: [match[1], match[2]],
  }));
}
