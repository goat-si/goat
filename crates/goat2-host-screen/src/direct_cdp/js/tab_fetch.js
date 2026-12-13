(async function (targetUrl, maxBytes, ms, format, maxPdfBytes) {
  // tabFetch.ts executeTabFetch, run in the isolated world: page scripts cannot replace fetch here.
  function decodeHtmlEntities(input) {
    return input
      .replace(/&nbsp;/gi, " ")
      .replace(/&lt;/gi, "<")
      .replace(/&gt;/gi, ">")
      .replace(/&quot;/gi, "\"")
      .replace(/&#39;|&apos;/gi, "'")
      .replace(/&amp;/gi, "&");
  }
  function renderHtmlBody(html, fmt) {
    var out = html
      .replace(/<(script|style|noscript|template|svg)\b[^>]*>[\s\S]*?<\/\1>/gi, " ")
      .replace(/<!--[\s\S]*?-->/g, " ");
    if (fmt === "markdown") {
      out = out
        .replace(/<h([1-6])\b[^>]*>([\s\S]*?)<\/h\1>/gi, function (_m, level, inner) {
          var prefix = "######".slice(0, Math.max(1, Math.min(6, Number(level))));
          return "\n\n" + prefix + " " + inner.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim() + "\n\n";
        })
        .replace(/<a\b[^>]*href=["']([^"']+)["'][^>]*>([\s\S]*?)<\/a>/gi, function (_m, href, inner) {
          var label = inner.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
          return label ? "[" + label + "](" + href + ")" : href;
        })
        .replace(/<li\b[^>]*>([\s\S]*?)<\/li>/gi, function (_m, inner) {
          var text = inner.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
          return text ? "\n- " + text : "";
        })
        .replace(/<(?:br|hr)\b[^>]*\/?>/gi, "\n")
        .replace(/<\/(?:p|div|section|article|tr|blockquote|pre)>/gi, "\n\n");
    } else {
      out = out
        .replace(/<(?:br|hr)\b[^>]*\/?>/gi, "\n")
        .replace(/<\/(?:p|div|section|article|li|tr|h[1-6]|blockquote|pre)>/gi, "\n");
    }
    return decodeHtmlEntities(out.replace(/<[^>]+>/g, " "))
      .replace(/[ \t]+\n/g, "\n")
      .replace(/\n{3,}/g, "\n\n")
      .replace(/[ \t]{2,}/g, " ")
      .trim();
  }
  var controller = typeof AbortController === "function" ? new AbortController() : null;
  var timerId = setTimeout(function () { if (controller) controller.abort(); }, ms);
  var crossOrigin = false;
  try { crossOrigin = new URL(targetUrl, location.href).origin !== location.origin; } catch (e) {}
  try {
    var init = { method: "GET", credentials: "same-origin", redirect: "follow" };
    if (controller) init.signal = controller.signal;
    var res = await fetch(targetUrl, init);
    var contentType = res.headers ? (res.headers.get("content-type") || "") : "";
    var rawContentLength = res.headers ? Number(res.headers.get("content-length") || "") : NaN;
    var truncated = false;
    var chunks = [];
    var total = 0;
    // A PDF (by its type, or by "%PDF-" in its first KiB when a server labels it as a download) is read up to its own
    // cap and handed over as base64: the host extracts its text, so its bytes never reach the agent.
    var isPdf = /^application\/(?:x-)?pdf(?:\s*;|$)/i.test(contentType.trim());
    // The first KiB is gathered across chunks: a "%PDF-" split between two reads still marks a PDF.
    var headParts = [];
    var headLen = 0;
    var sniffPdf = function (bytes) {
      for (var h = 0; h < bytes.byteLength && headLen < 1024; h++) {
        headParts.push(String.fromCharCode(bytes[h]));
        headLen += 1;
      }
      return headParts.join("").indexOf("%PDF-") !== -1;
    };
    if (res.body && typeof res.body.getReader === "function") {
      var reader = res.body.getReader();
      while (true) {
        var step = await reader.read();
        if (step.done) break;
        var chunk = step.value;
        if (!isPdf && headLen < 1024 && sniffPdf(chunk)) isPdf = true;
        var cap = isPdf ? maxPdfBytes : maxBytes;
        if (total + chunk.byteLength > cap) {
          chunks.push(chunk.subarray(0, Math.max(0, cap - total)));
          truncated = true;
          try { await reader.cancel(); } catch (e) {}
          break;
        }
        chunks.push(chunk);
        total += chunk.byteLength;
      }
    } else {
      var whole = new Uint8Array(await res.arrayBuffer());
      if (!isPdf && sniffPdf(whole)) isPdf = true;
      var wholeCap = isPdf ? maxPdfBytes : maxBytes;
      if (whole.byteLength > wholeCap) { truncated = true; whole = whole.subarray(0, wholeCap); }
      chunks.push(whole);
    }
    var merged = new Uint8Array(chunks.reduce(function (acc, c) { return acc + c.byteLength; }, 0));
    var off = 0;
    for (var i = 0; i < chunks.length; i++) { merged.set(chunks[i], off); off += chunks[i].byteLength; }
    var byteLength = isFinite(rawContentLength) && rawContentLength > 0 ? rawContentLength : merged.byteLength;
    if (isPdf) {
      var latin1Parts = [];
      for (var p = 0; p < merged.byteLength; p += 8192) latin1Parts.push(String.fromCharCode.apply(null, merged.subarray(p, Math.min(merged.byteLength, p + 8192))));
      return { kind: "ok", url: res.url || targetUrl, status: res.status, ok: res.ok, contentType: contentType, text: "", bodyBase64: btoa(latin1Parts.join("")), byteLength: byteLength, truncated: truncated };
    }
    var body = new TextDecoder("utf-8", { fatal: false }).decode(merged);
    var isHtml = contentType.toLowerCase().indexOf("html") !== -1 || /^\s*<!doctype\s+html/i.test(body) || /^\s*<html\b/i.test(body);
    return { kind: "ok", url: res.url || targetUrl, status: res.status, ok: res.ok, contentType: contentType, text: isHtml ? renderHtmlBody(body, format) : body, byteLength: byteLength, truncated: truncated };
  } catch (err) {
    return { kind: "err", message: String(err && err.message ? err.message : err), crossOrigin: crossOrigin };
  } finally {
    clearTimeout(timerId);
  }
})
