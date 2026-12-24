// The provider sign-in terminal, as Settings > Providers shows it: the transcript as plain text (escape sequences out,
// an OSC 8 hyperlink keeps its visible text) with its https links clickable, and the masked line input that answers it.
// A remote viewer whose browser cannot reach the provider machine's localhost callback opens the printed link here and
// pastes the code it shows.
import type { ReactNode } from "react";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { safeHttpUrl } from "../lib/safeHttpUrl.ts";
import { MUTED, text } from "./ui.tsx";

/** Terminal output as plain text: CSI, OSC and two-character escapes removed, CR LF and lone CR as new lines, other
 * control characters dropped. */
export function terminalText(output: string): string {
  const parts: string[] = [];
  for (let i = 0; i < output.length; i++) {
    const c = output.charAt(i);
    if (c === "\u001b") {
      const next = output[i + 1];
      if (next === "[") {
        i += 2;
        while (i < output.length && !(output.charAt(i) >= "@" && output.charAt(i) <= "~")) i++;
      } else if (next === "]") {
        i += 2;
        while (i < output.length && output[i] !== "\u0007" && !(output[i] === "\u001b" && output[i + 1] === "\\")) i++;
        if (output[i] === "\u001b") i++;
      } else {
        i++;
      }
      continue;
    }
    if (c === "\r") {
      parts.push("\n");
      if (output[i + 1] === "\n") i++;
      continue;
    }
    if (c === "\n" || c === "\t" || c >= " ") parts.push(c === "\u007f" ? "" : c);
  }
  return parts.join("");
}

const LINK = /https:\/\/[^\s"'<>\u0060]+/g;

/** The transcript with each https link that passes safeHttpUrl as a link that opens through `onOpen`. */
export function SignInTranscript({ output, onOpen }: { output: string; onOpen: (url: string) => void }) {
  const plain = terminalText(output);
  const parts: ReactNode[] = [];
  let last = 0;
  for (const match of plain.matchAll(LINK)) {
    const raw = match[0].replace(/[.,;:)\]}!]+$/u, "");
    const url = safeHttpUrl(raw);
    if (!url) continue;
    const at = match.index ?? 0;
    parts.push(plain.slice(last, at));
    parts.push(<a key={at} href={url} onClick={(ev) => { ev.preventDefault(); onOpen(url); }} style={{ color: "inherit", textDecoration: "underline", wordBreak: "break-all" }}>{raw}</a>);
    last = at + raw.length;
  }
  parts.push(plain.slice(last));
  return <pre style={{ margin: 0, maxHeight: 160, overflow: "auto", whiteSpace: "pre-wrap", ...text(12, MUTED), fontFamily: "ui-monospace, Menlo, monospace" }}>{parts}</pre>;
}

/** The masked line input: what is typed goes to the terminal once, with Enter, and is not kept (it may be a secret). */
export function TerminalLineInput({ label, placeholder, value, onChange, onSend }: { label: string; placeholder: string; value: string; onChange: (v: string) => void; onSend: () => void }) {
  return (
    <input aria-label={label} type="password" autoComplete="off" value={value} placeholder={placeholder}
      onChange={(ev) => onChange(ev.target.value)}
      onKeyDown={(ev) => { if (isImeComposingEvent(ev)) return; if (ev.key === "Enter") { ev.preventDefault(); onSend(); } }}
      style={{ all: "unset", boxSizing: "border-box", flex: "1 1 0%", height: 28, paddingInline: 8, borderRadius: "calc(var(--radius-control) - 2px)", boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", ...text(13) }} />
  );
}
