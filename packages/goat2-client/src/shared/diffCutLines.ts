// A withheld file's diff line the server cut short ends in this note, which clients style apart.
const CUT_LINE_NOTE = / …\[[\d,]+ more characters\]$/;

export function hasCutLines(patch: string): boolean {
  return new RegExp(CUT_LINE_NOTE.source, "m").test(patch);
}
