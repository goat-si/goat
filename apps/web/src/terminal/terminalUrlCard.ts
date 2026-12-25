// What the terminal's URL card says. The text comes from whatever program runs there, so nothing in it is trusted: the
// address is parsed, never requested, and shown as the browser would open it. A look-alike host reads in its xn-- form,
// hidden and right-to-left characters read as codes, and a name in front of an @ is not mistaken for the host.
export interface TerminalUrlCardText {
  readonly host: string;
  readonly url: string;
}

export function terminalUrlCard(text: string): TerminalUrlCardText | null {
  if (!/^https?:\/\//i.test(text) || !URL.canParse(text)) return null;
  const { host, href } = new URL(text);
  return host === "" ? null : { host, url: href };
}
