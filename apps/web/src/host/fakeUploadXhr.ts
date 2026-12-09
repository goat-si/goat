import type { ChatAttachment } from "@goat2/contracts-rs";

/** Intercept only the demo host's upload path; all other requests use the browser's XHR unchanged. */
export function installFakeUploadXhr(upload: (token: string, bytes: Uint8Array) => { status: number; attachment?: ChatAttachment }): () => void {
  const Native = window.XMLHttpRequest;
  class DemoXHR extends Native {
    private token: string | null = null;
    private cancelled = false;
    override open(method: string, url: string | URL, async = true, username?: string | null, password?: string | null): void {
      this.token = null;
      this.cancelled = false;
      Reflect.deleteProperty(this, "status");
      Reflect.deleteProperty(this, "responseText");
      const parsed = new URL(String(url), window.location.href);
      const token = /^\/api\/attachments\/upload\/([A-Za-z0-9_.-]+)$/.exec(parsed.pathname)?.[1];
      if (parsed.origin === window.location.origin && !parsed.search && token !== undefined && (method.toUpperCase() === "POST" || method.toUpperCase() === "PUT")) {
        this.token = token;
      }
      super.open(method, url, async, username, password);
    }
    override send(body?: Document | XMLHttpRequestBodyInit | null): void {
      if (this.token === null) { super.send(body); return; }
      const token = this.token;
      let blob: Blob;
      if (body instanceof Blob) blob = body;
      else if (typeof body === "string" || body instanceof ArrayBuffer) blob = new Blob([body]);
      else if (ArrayBuffer.isView(body)) blob = new Blob([new Uint8Array(body.buffer, body.byteOffset, body.byteLength).slice().buffer]);
      else { this.respond(400); return; }
      const reader = new FileReader();
      reader.onerror = () => { if (!this.cancelled) this.dispatchEvent(new ProgressEvent("error")); };
      reader.onload = () => {
        if (this.cancelled) return;
        const bytes = new Uint8Array(reader.result as ArrayBuffer);
        this.upload.dispatchEvent(new ProgressEvent("progress", { lengthComputable: true, loaded: bytes.length, total: bytes.length }));
        const result = upload(token, bytes);
        this.respond(result.status, result.attachment);
      };
      reader.readAsArrayBuffer(blob);
    }
    override abort(): void {
      if (this.token === null) { super.abort(); return; }
      this.cancelled = true;
      this.dispatchEvent(new ProgressEvent("abort"));
      this.dispatchEvent(new ProgressEvent("loadend"));
    }
    private respond(status: number, attachment?: ChatAttachment) {
      Object.defineProperty(this, "status", { configurable: true, value: status });
      Object.defineProperty(this, "responseText", { configurable: true, value: attachment ? JSON.stringify(attachment) : "" });
      this.dispatchEvent(new ProgressEvent("load"));
      this.dispatchEvent(new ProgressEvent("loadend"));
    }
  }
  window.XMLHttpRequest = DemoXHR;
  return () => { if (window.XMLHttpRequest === DemoXHR) window.XMLHttpRequest = Native; };
}
