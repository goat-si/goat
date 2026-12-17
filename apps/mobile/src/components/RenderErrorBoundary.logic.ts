const PREVIEW_LIMIT = 300;

function splitsSurrogatePair(text: string, index: number): boolean {
  if (index <= 0 || index >= text.length) return false;
  const high = text.charCodeAt(index - 1);
  const low = text.charCodeAt(index);
  return high >= 0xd800 && high <= 0xdbff && low >= 0xdc00 && low <= 0xdfff;
}

export function errorDetailsPreview(details: string) {
  const firstLine = details.split("\n", 1)[0] ?? "";
  return firstLine.slice(
    0,
    splitsSurrogatePair(firstLine, PREVIEW_LIMIT) ? PREVIEW_LIMIT - 1 : PREVIEW_LIMIT,
  );
}

const COMPONENT_STACK_MARKER = "\nComponent stack:\n";
// "    at name (address at main.jsbundle:1:812345)" in Hermes, "    in Name" in older component stacks.
const FRAME_NAME = /^\s*(?:at|in)\s+([^\s(]+)/;
// Frames that name no code of ours: Hermes' unnamed closures and the call/apply trampolines.
const UNNAMED_FRAMES = new Set(["anonymous", "apply", "call", "<anonymous>"]);

function firstFrameName(lines: ReadonlyArray<string>): string | null {
  for (const line of lines) {
    const name = FRAME_NAME.exec(line)?.[1];
    if (name && !UNNAMED_FRAMES.has(name) && !name.startsWith("?anon_")) return name;
  }
  return null;
}

/**
 * The function that threw and the component that rendered it, read from the details the boundary
 * builds ("<stack>\nComponent stack:\n<component stack>"). Release Hermes messages never name the
 * value they called ("Object is not a function"), so a screenshot of the technical details needs
 * these two names to point at the code; empty when the details carry neither.
 */
export function errorDetailsLocation(details: string): string {
  const marker = details.indexOf(COMPONENT_STACK_MARKER);
  const stack = (marker < 0 ? details : details.slice(0, marker)).split("\n").slice(1);
  const components = marker < 0 ? [] : details.slice(marker + COMPONENT_STACK_MARKER.length).split("\n");
  const frame = firstFrameName(stack);
  const component = firstFrameName(components);
  return [frame && `at ${frame}`, component && `in ${component}`].filter(Boolean).join("\n");
}
