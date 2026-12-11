// The page-side half of tab.fetch() on the desktop: a same-context GET run in the tab through Runtime.evaluate, its
// body read within a size cap. HTML and text come back decoded; a PDF (by type, or by "%PDF-" in its first KiB) is
// read up to its own cap and comes back as base64 for extraction on the desktop.

const MAX_FETCH_BODY_BYTES = 256 * 1024;
/** A PDF is read whole up to the tab.pdf() size cap: its text is extracted on the desktop, never sent as bytes. */
const MAX_FETCH_PDF_BYTES = 4 * 1024 * 1024;

/** The expression that fetches the URL from the page within the timeout. */
export function tabFetchExpression(url: string, timeoutMs: number): string {
  return `(async (targetUrl, maxBytes, maxPdfBytes, ms) => {
          const controller = typeof AbortController === "function" ? new AbortController() : null;
          const timerId = setTimeout(() => { if (controller) controller.abort(); }, ms);
          let crossOrigin = false;
          try {
            crossOrigin = new URL(targetUrl, window.location.href).origin !== window.location.origin;
          } catch {}
          try {
            const res = await fetch(targetUrl, {
              method: "GET",
              credentials: "same-origin",
              redirect: "follow",
              ...(controller ? { signal: controller.signal } : {}),
            });
            const contentType = res.headers ? (res.headers.get("content-type") || "") : "";
            const rawContentLength = res.headers ? Number(res.headers.get("content-length") || "") : NaN;
            // A PDF (by its type, or by "%PDF-" in its first KiB when a server labels it as a download) is read up to
            // its own larger cap and handed over as base64: its bytes are extracted to text on the desktop.
            let isPdf = /^application\\/(?:x-)?pdf(?:\\s*;|$)/i.test(contentType.trim());
            // The first KiB is gathered across chunks: a "%PDF-" split between two reads still marks a PDF.
            let head = "";
            const sniffPdf = (bytes) => {
              for (let i = 0; i < bytes.byteLength && head.length < 1024; i += 1) head += String.fromCharCode(bytes[i]);
              return head.includes("%PDF-");
            };
            const latin1 = (bytes) => {
              let out = "";
              for (let i = 0; i < bytes.byteLength; i += 8192) out += String.fromCharCode(...bytes.subarray(i, Math.min(bytes.byteLength, i + 8192)));
              return out;
            };
            let truncated = false; let merged; let byteLength = 0;
            if (res.body && typeof res.body.getReader === "function") {
              const reader = res.body.getReader(); const chunks = []; let total = 0;
              while (true) {
                const step = await reader.read();
                if (step.done) break;
                const chunk = step.value;
                if (!isPdf && head.length < 1024 && sniffPdf(chunk)) isPdf = true;
                const cap = isPdf ? maxPdfBytes : maxBytes;
                if (total + chunk.byteLength > cap) {
                  chunks.push(chunk.subarray(0, Math.max(0, cap - total))); truncated = true;
                  try { await reader.cancel(); } catch {}
                  break;
                }
                chunks.push(chunk); total += chunk.byteLength;
              }
              merged = new Uint8Array(chunks.reduce((acc, c) => acc + c.byteLength, 0));
              let off = 0; for (const c of chunks) { merged.set(c, off); off += c.byteLength; }
              byteLength = Number.isFinite(rawContentLength) && rawContentLength > 0 ? rawContentLength : merged.byteLength;
            } else {
              const buf = new Uint8Array(await res.arrayBuffer());
              if (!isPdf && sniffPdf(buf)) isPdf = true;
              const cap = isPdf ? maxPdfBytes : maxBytes;
              byteLength = Number.isFinite(rawContentLength) && rawContentLength > 0 ? rawContentLength : buf.byteLength;
              truncated = buf.byteLength > cap;
              merged = truncated ? buf.subarray(0, cap) : buf;
            }
            if (isPdf) return { kind: "ok", url: res.url || targetUrl, status: res.status, ok: res.ok, contentType, bodyBase64: btoa(latin1(merged)), byteLength, truncated };
            const rawText = new TextDecoder("utf-8", { fatal: false }).decode(merged);
            return { kind: "ok", url: res.url || targetUrl, status: res.status, ok: res.ok, contentType, body: rawText, byteLength, truncated };
          } catch (err) {
            return { kind: "err", message: String(err && err.message ? err.message : err), crossOrigin };
          } finally {
            clearTimeout(timerId);
          }
        })(${JSON.stringify(url)}, ${MAX_FETCH_BODY_BYTES}, ${MAX_FETCH_PDF_BYTES}, ${timeoutMs})`;
}
