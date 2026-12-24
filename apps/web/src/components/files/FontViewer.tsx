import { useEffect, useState } from "react";

import { useTheme } from "~/hooks/useTheme";

import { FileSurfaceLoading } from "./fileSurfaceChrome";
import "../../i18n/groups/fileView.ts";
import { useWebT, webT } from "../../i18n/index.ts";

const MAX_FONT_BYTES = 10 * 1024 * 1024;

async function readFont(src: string, signal: AbortSignal) {
  const response = await fetch(src, { signal });
  if (!response.ok) throw new Error(webT("fileView.font.loadFailed"));
  if (Number(response.headers.get("content-length")) > MAX_FONT_BYTES)
    throw new Error(webT("fileView.font.tooLarge"));
  const reader = response.body?.getReader();
  if (!reader) throw new Error(webT("fileView.font.unavailable"));
  const chunks: Uint8Array<ArrayBuffer>[] = [];
  let length = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      length += value.length;
      if (length > MAX_FONT_BYTES) throw new Error(webT("fileView.font.tooLarge"));
      chunks.push(value);
    }
  } finally {
    await reader.cancel();
  }
  const blob = new Blob(chunks);
  await new FontFace("file-preview", await blob.arrayBuffer()).load();
  return await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.addEventListener("load", () => resolve(String(reader.result)), { once: true });
    reader.addEventListener("error", () => reject(new Error(webT("fileView.font.decodeFailed"))), {
      once: true,
    });
    reader.readAsDataURL(blob);
  });
}

const fontColors = (style = getComputedStyle(document.documentElement)) =>
  [style.getPropertyValue("--background"), style.getPropertyValue("--foreground")] as const;

export default function FontViewer(props: { readonly src: string; readonly name: string }) {
  const t = useWebT();
  const { theme, resolvedTheme, themeHalves } = useTheme();
  const [[background, foreground], setColors] = useState(fontColors);
  // oxlint-disable-next-line goat/react-effect-budget -- Read the host DOM's applied theme tokens so the sandboxed font preview receives the current palette.
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- Read tokens after useTheme applies the selected palette.
    setColors(fontColors());
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Theme values invalidate the palette read from the host DOM.
  }, [theme, resolvedTheme, themeHalves]);
  const [data, setData] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Load the font from its URL and abort the request and timeout when the source changes or unmounts.
  useEffect(() => {
    const controller = new AbortController();
    const timeout = setTimeout(() => {
      setError(webT("fileView.font.timeout"));
      controller.abort();
    }, 30_000);
    void readFont(props.src, controller.signal)
      .then((value) => {
        if (!controller.signal.aborted) setData(value);
      })
      .catch((cause: unknown) => {
        if (!controller.signal.aborted)
          setError(cause instanceof Error ? cause.message : webT("fileView.font.damaged"));
      })
      .finally(() => clearTimeout(timeout));
    return () => {
      controller.abort();
      clearTimeout(timeout);
    };
  }, [props.src]);
  if (error)
    return (
      <div
        role="alert"
        className="flex min-h-0 flex-1 flex-col items-center justify-center gap-1 px-6 text-center"
      >
        <p className="text-sm font-medium">{t("files.preview.noPreview")}</p>
        <p className="max-w-sm text-xs leading-relaxed text-muted-foreground">
          {t("fileView.font.errorHint", { error })}
        </p>
      </div>
    );
  if (!data) return <FileSurfaceLoading />;
  const srcDoc = `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; font-src data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'"><style>@font-face{font-family:preview;src:url('${data}')}html{color-scheme:${resolvedTheme};background:${background};color:${foreground}}body{margin:0;padding:32px;font-family:preview;overflow-wrap:anywhere}h1{font-size:40px;font-weight:normal}p{line-height:1.4}small{font:12px monospace;display:block;opacity:.6;margin-bottom:8px}</style></head><body><h1>Font preview</h1><p style="font-size:24px">ABCDEFGHIJKLMNOPQRSTUVWXYZ<br>abcdefghijklmnopqrstuvwxyz<br>0123456789 !?&amp;@#%(){}[]</p>${[12, 16, 24, 40, 64].map((size) => `<p style="font-size:${size}px"><small>${size} px</small>The quick brown fox jumps over the lazy dog.</p>`).join("")}</body></html>`;
  return (
    <iframe title={props.name} srcDoc={srcDoc} sandbox="" className="min-h-0 flex-1 border-0" />
  );
}
