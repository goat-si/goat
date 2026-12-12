import { expect, it } from "vitest";
import { tokenizeShellCommand, withoutShellLineContinuations } from "./commandParsing.ts";

it("keeps shell token quoting, escapes and UTF-16 text", () => {
  expect(tokenizeShellCommand("")).toEqual([]);
  expect(tokenizeShellCommand(String.raw`one 'two words' a\ b "four"`)).toEqual([
    "one", "two words", "a b", "four",
  ]);
  const long = `${"a".repeat(100_000)}😀\ud800`;
  expect(tokenizeShellCommand(`'${long}'`)).toEqual([long]);
  expect(withoutShellLineContinuations(`a\\\nb '${long}'`)).toBe(`ab '${long}'`);
});

// Differential check against the tokenizer as it was on base (string concatenation, regex re-test of the token at every
// backslash): the parts-and-state rewrite must give the same tokens for every input.
function referenceTokenize(command: string): string[] | null {
  const input = command.trim();
  const tokens: string[] = [];
  let current = "";
  let quote: '"' | "'" | null = null;
  let escaping = false;
  let inBackticks = false;
  let substitutionDepth = 0;
  let parameterExpansionDepth = 0;
  let tokenStarted = false;

  for (let index = 0; index < input.length; index += 1) {
    const character = (input[index] as string);
    if (escaping) {
      current += character;
      escaping = false;
      tokenStarted = true;
      continue;
    }
    if (character === "\\" && quote !== "'") {
      const nextCharacter = input[index + 1];
      const isWindowsPath = quote === null && /^(?:[A-Za-z]:|\.{1,2})(?:\\[^\s]*)?$/u.test(current);
      if (
        (quote === '"' || isWindowsPath) &&
        nextCharacter !== undefined &&
        nextCharacter !== '"' &&
        nextCharacter !== "\\" &&
        nextCharacter !== "$" &&
        nextCharacter !== "`" &&
        nextCharacter !== "\n"
      ) {
        current += character;
        tokenStarted = true;
        continue;
      }
      escaping = true;
      tokenStarted = true;
      continue;
    }
    if (inBackticks) {
      current += character;
      if (character === "`") inBackticks = false;
      tokenStarted = true;
      continue;
    }
    if (quote !== null) {
      if (character === quote) {
        quote = null;
      } else {
        current += character;
      }
      tokenStarted = true;
      continue;
    }
    if (character === "`") {
      current += character;
      inBackticks = true;
      tokenStarted = true;
      continue;
    }
    if (character === "$" && input[index + 1] === "{") {
      current += "${";
      parameterExpansionDepth += 1;
      tokenStarted = true;
      index += 1;
      continue;
    }
    if (character === "{" && parameterExpansionDepth > 0) {
      current += character;
      parameterExpansionDepth += 1;
      tokenStarted = true;
      continue;
    }
    if (character === "}" && parameterExpansionDepth > 0) {
      current += character;
      parameterExpansionDepth -= 1;
      tokenStarted = true;
      continue;
    }
    if (character === "$" && input[index + 1] === "(") {
      current += "$(";
      substitutionDepth += 1;
      tokenStarted = true;
      index += 1;
      continue;
    }
    if (character === "(") {
      current += character;
      substitutionDepth += 1;
      tokenStarted = true;
      continue;
    }
    if (character === ")" && substitutionDepth > 0) {
      current += character;
      substitutionDepth -= 1;
      tokenStarted = true;
      continue;
    }
    if (character === '"' || character === "'") {
      quote = character;
      tokenStarted = true;
      continue;
    }
    if (/\s/u.test(character)) {
      if (substitutionDepth > 0 || parameterExpansionDepth > 0) {
        current += character;
        tokenStarted = true;
        continue;
      }
      if (tokenStarted) {
        tokens.push(current);
        current = "";
        tokenStarted = false;
      }
      continue;
    }
    current += character;
    tokenStarted = true;
  }

  if (
    quote !== null ||
    escaping ||
    inBackticks ||
    substitutionDepth > 0 ||
    parameterExpansionDepth > 0
  ) {
    return null;
  }
  if (tokenStarted) tokens.push(current);
  return tokens;
}


function seededInputs(count: number): string[] {
  const alphabet = ["a", "b", "C", "z", ":", ".", "..", "\\", "'", '"', "$", "(", ")", "{", "}", "`", " ", "\t", "\n", "/", "-", "😀", "\ud800", "x\\y", "C:\\", ".\\", "${", "$("];
  let seed = 0x2545f491;
  const next = () => {
    seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5;
    return (seed >>> 0) / 0x1_0000_0000;
  };
  const inputs: string[] = [];
  for (let i = 0; i < count; i += 1) {
    const length = 1 + Math.floor(next() * 24);
    const parts: string[] = [];
    for (let j = 0; j < length; j += 1) parts.push(alphabet[Math.floor(next() * alphabet.length)] as string);
    inputs.push(parts.join(""));
  }
  return inputs;
}

it("tokenizes every input exactly as the base tokenizer did, Windows paths included", () => {
  const handpicked = [
    String.raw`dir C:\Users\me\file.txt`,
    String.raw`type .\a\b ..\c d:\x\y`,
    String.raw`echo C:\path\ with\ space "C:\quoted\path" 'C:\single'`,
    String.raw`cmd .\ \x a\b`,
    String.raw`git -C ..\repo log $(echo \\nested "x y") \`a b\` ` + "${HOME}" + String.raw`\dir`,
    String.raw`x:\ y`,
    String.raw`..\..\x\\y`,
    String.raw`C:x\y`,
    String.raw`ab:\c`,
  ];
  for (const input of [...handpicked, ...seededInputs(5_000)]) {
    expect(tokenizeShellCommand(input), JSON.stringify(input)).toEqual(referenceTokenize(input));
  }
});
