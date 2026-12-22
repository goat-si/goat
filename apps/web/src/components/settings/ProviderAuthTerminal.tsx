import { HostErrorText } from "../../i18n/HostErrorText";
import { useWebT, webT } from "../../i18n/index.ts";
// Seam for v1 apps/web/src/components/settings/ProviderAuthTerminal.tsx (goat 916b5ccc1b2).
import type { ProviderAuthResponse } from "@goat2/contracts";
import { useEffect, useRef, useState } from "react";
import { GhosttyTerminalSurface } from "../../terminal/ghostty/surface";
import { TerminalPasteConfirmModal } from "../../terminal/TerminalPasteConfirmModal";
import { useTerminalPasteConfirm } from "../../terminal/useTerminalPasteConfirm";
import { ensureLocalApi } from "../../localApi";
import { useStableCallback } from "../../hooks/useStableCallback";
import { terminalThemeFromApp } from "../ThreadTerminalDrawer";

export default function ProviderAuthTerminal({
  output,
  outputOffset,
  onResponse,
}: {
  readonly output: string;
  readonly outputOffset?: number | undefined;
  readonly onResponse: (response: Extract<ProviderAuthResponse, { type: "terminal" }>) => void;
}) {
  const t = useWebT();
  const [surface, setSurface] = useState<GhosttyTerminalSurface | null>(null);
  const written = useRef(0);
  const [error, setError] = useState<string | null>(null);
  // The surface captures its callbacks once at creation.
  const respond = useStableCallback(onResponse);
  // The two functions never change. The whole object does with each question, and would make mountSurface a new ref.
  const { report, ask: askPaste, answer: answerPaste } = useTerminalPasteConfirm();
  const offset = outputOffset ?? output.length;
  useEffect(() => {
    if (!surface) return;
    const delta = offset - written.current;
    if (delta > 0 && delta <= output.length) surface.write(output.slice(-delta));
    else if (delta !== 0) surface.resetAndWrite(output);
    written.current = offset;
  }, [surface, output, offset]);
  // A new callback ref would dispose the terminal when setSurface triggers a render.
  const mountSurface = (element: HTMLDivElement | null) => {
    if (!element) return;
    let disposed = false;
    let created: GhosttyTerminalSurface | null = null;
    void GhosttyTerminalSurface.create(element, {
      theme: terminalThemeFromApp(element),
      font: { size: 13 },
      onData: (data) => respond({ type: "terminal", data }),
      confirmPaste: askPaste,
      onResize: (cols, rows) => respond({ type: "terminal", data: "", size: { cols, rows } }),
      onSelectionChange: () => {},
      beforeKey: (event) => event.key !== "Tab",
      onLinkActivate: (url) => {
        if (/^https?:\/\//i.test(url))
          void ensureLocalApi()
            .shell.openExternal(url)
            .catch(() => setError(webT("terminal.providerLinkFailed")));
      },
    })
      .then((terminal) => {
        if (disposed) {
          terminal.dispose();
          return;
        }
        created = terminal;
        written.current = 0;
        setSurface(terminal);
      })
      .catch(() => {
        if (!disposed) setError(webT("terminal.providerLoadFailed"));
      });
    return () => {
      disposed = true;
      answerPaste("cancel");
      created?.dispose();
      setSurface(null);
    };
  };
  return (
    <>
      <div
        ref={mountSurface}
        aria-label={t("terminal.providerSignIn")}
        className="relative h-64 overflow-hidden rounded-md border border-border"
      />
      <TerminalPasteConfirmModal report={report} onChoice={answerPaste} />
      {error ? (
        <p role="alert" className="text-destructive">
          <HostErrorText message={error} />
        </p>
      ) : null}
    </>
  );
}
