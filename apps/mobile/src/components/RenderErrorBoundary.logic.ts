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
// A whole indented frame line: "    at name (address at main.jsbundle:1:812345)" or "    at name (native)" in
// Hermes, "    at Name" or "    in Name" in component stacks. The name is a (dotted) identifier, so a bare
// path ("at brokenScreen.tsx:42"), a URL or a line of prose never reads as one.
const FRAME = /^\s+(?:at|in)\s+([A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)*)(?:\s+\(([^()]*)\))?\s*$/;
const SOURCE_FILE = /\.(?:[cm]?[jt]sx?|jsbundle|bundle|hbc)$/;
// Frames that name no code of ours: Hermes' unnamed closures and the call/apply trampolines.
const UNNAMED_FRAMES = new Set(["anonymous", "apply", "call"]);

function firstFrameName(lines: ReadonlyArray<string>): string | null {
  for (const line of lines) {
    const frame = FRAME.exec(line);
    const name = frame?.[1];
    if (!name || UNNAMED_FRAMES.has(name) || SOURCE_FILE.test(name)) continue;
    // Builtins such as Array.prototype.map run as "(native)" frames before the code that called them.
    if (frame[2] === "native") continue;
    return name;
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
