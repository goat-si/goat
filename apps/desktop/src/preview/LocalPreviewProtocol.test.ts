import assert from "node:assert/strict";
import { mkdtemp, mkdir, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  createLocalPreviewProtocol,
  isLocalPreviewUrl,
  LOCAL_PREVIEW_CUSTOM_SCHEME,
  LOCAL_PREVIEW_SCHEME,
  LOCAL_PREVIEW_TOKEN_PATTERN,
  LocalPreviewPathError,
} from "./LocalPreviewProtocol.ts";

const tokenFor = (n: number): string => n.toString(16).padStart(48, "0");

describe("LocalPreviewProtocol", () => {
  it("validates goat2-local-preview URLs strictly", () => {
    const validToken = "a".repeat(48);
    assert.equal(LOCAL_PREVIEW_SCHEME, "goat2-local-preview");
    assert.equal(LOCAL_PREVIEW_TOKEN_PATTERN.test(validToken), true);
    assert.equal(isLocalPreviewUrl(`goat2-local-preview://${validToken}/index.html`), true);
    assert.equal(isLocalPreviewUrl(`goat2-local-preview://${validToken}/dir/doc.pdf?x=1#page=2`), true);

    assert.equal(isLocalPreviewUrl(""), false);
    assert.equal(isLocalPreviewUrl("https://example.com/index.html"), false);
    assert.equal(isLocalPreviewUrl("file:///etc/passwd"), false);
    assert.equal(isLocalPreviewUrl(`goat2-local-preview://${"A".repeat(48)}/index.html`), false);
    assert.equal(isLocalPreviewUrl(`goat2-local-preview://${"a".repeat(47)}/index.html`), false);
    assert.equal(isLocalPreviewUrl(`goat2-local-preview://${"a".repeat(49)}/index.html`), false);
    assert.equal(isLocalPreviewUrl(`goat2-local-preview://not-hex-token/index.html`), false);
    assert.equal(isLocalPreviewUrl(`goat2-local-preview://user@${validToken}/index.html`), false);
    assert.equal(isLocalPreviewUrl(`goat2-local-preview://user:pass@${validToken}/index.html`), false);
    assert.equal(isLocalPreviewUrl(`goat2-local-preview://${validToken}:8080/index.html`), false);
  });

  it("declares secure isolated custom scheme privileges without service workers or CSP bypass", () => {
    assert.equal(LOCAL_PREVIEW_CUSTOM_SCHEME.scheme, "goat2-local-preview");
    assert.deepEqual(LOCAL_PREVIEW_CUSTOM_SCHEME.privileges, {
      standard: true,
      secure: true,
      supportFetchAPI: true,
      corsEnabled: true,
      stream: true,
      allowServiceWorkers: false,
      bypassCSP: false,
    });
  });

  it("serves HTML scoped to its own directory while blocking sibling workspace files, dotfiles, symlink escapes and traversal", async () => {
    const baseDir = await mkdtemp(join(tmpdir(), "goat2-local-preview-"));
    try {
      const workspaceDir = join(baseDir, "workspace");
      const docsDir = join(workspaceDir, "docs");
      const outsideDir = join(baseDir, "outside");
      await mkdir(join(docsDir, "assets"), { recursive: true });
      await mkdir(outsideDir, { recursive: true });

      const htmlPath = join(docsDir, "index.html");
      await writeFile(htmlPath, "<h1>Hello</h1>", "utf8");
      await writeFile(join(docsDir, "assets", "app.css"), "body { color: red; }", "utf8");
      await writeFile(join(docsDir, "assets", "logo.svg"), "<svg></svg>", "utf8");
      await writeFile(join(docsDir, "assets", "data.bin"), new Uint8Array([1, 2, 3]));
      await writeFile(join(workspaceDir, "terraform.tfstate"), '{"secret":"nope"}', "utf8");
      const secretPath = join(outsideDir, "secret.txt");
      await writeFile(secretPath, "TOP_SECRET", "utf8");
      await symlink(secretPath, join(docsDir, "escape.txt"));
      await symlink(outsideDir, join(docsDir, "outside-link"));

      let counter = 1;
      const protocol = createLocalPreviewProtocol({
        randomToken: () => tokenFor(counter++),
        homeDir: outsideDir,
      });

      const { token, url } = await protocol.registerFile({
        filePath: "docs/index.html?view=1#top",
        workspaceRoot: workspaceDir,
      });
      assert.equal(token, tokenFor(1));
      assert.equal(url, `goat2-local-preview://${token}/index.html?view=1#top`);
      assert.equal(protocol.hasGrant(token), true);

      // Entry HTML response
      const htmlRes = await protocol.handleRequest(new Request(url));
      assert.equal(htmlRes.status, 200);
      assert.equal(await htmlRes.text(), "<h1>Hello</h1>");
      assert.equal(htmlRes.headers.get("content-type"), "text/html; charset=utf-8");
      assert.equal(htmlRes.headers.get("x-content-type-options"), "nosniff");
      assert.equal(htmlRes.headers.get("cross-origin-resource-policy"), "same-origin");
      assert.equal(htmlRes.headers.get("referrer-policy"), "no-referrer");
      assert.equal(htmlRes.headers.get("cache-control"), "no-store");
      assert.equal(htmlRes.headers.get("access-control-allow-origin"), null);
      assert.match(htmlRes.headers.get("content-security-policy") ?? "", /object-src 'none'/);
      assert.match(htmlRes.headers.get("content-security-policy") ?? "", /frame-ancestors 'none'/);

      // Relative CSS asset inside entry file's directory
      const cssRes = await protocol.handleRequest(
        new Request(`goat2-local-preview://${token}/assets/app.css`),
      );
      assert.equal(cssRes.status, 200);
      assert.equal(cssRes.headers.get("content-type"), "text/css; charset=utf-8");
      assert.equal(cssRes.headers.get("cross-origin-resource-policy"), "same-origin");
      assert.equal(cssRes.headers.get("content-security-policy"), "default-src 'none'; frame-ancestors 'none'");
      assert.equal(await cssRes.text(), "body { color: red; }");

      // Parent workspace file outside docs/ is NOT reachable
      const siblingWorkspaceRes = await protocol.handleRequest(
        new Request(`goat2-local-preview://${token}/terraform.tfstate`),
      );
      assert.equal(siblingWorkspaceRes.status, 404);
      const traversalToParent = await protocol.handleRequest({
        method: "GET",
        url: `goat2-local-preview://${token}/../terraform.tfstate`,
      } as Request);
      assert.equal(traversalToParent.status, 403);

      // SVG gets sandbox CSP
      const svgRes = await protocol.handleRequest(
        new Request(`goat2-local-preview://${token}/assets/logo.svg`),
      );
      assert.equal(svgRes.status, 200);
      assert.equal(svgRes.headers.get("content-type"), "image/svg+xml");
      assert.equal(
        svgRes.headers.get("content-security-policy"),
        "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; sandbox",
      );

      // Unknown extension gets application/octet-stream
      const binRes = await protocol.handleRequest(
        new Request(`goat2-local-preview://${token}/assets/data.bin`),
      );
      assert.equal(binRes.status, 200);
      assert.equal(binRes.headers.get("content-type"), "application/octet-stream");

      // HEAD returns empty body with Content-Length
      const headRes = await protocol.handleRequest(new Request(url, { method: "HEAD" }));
      assert.equal(headRes.status, 200);
      assert.equal(headRes.body, null);
      assert.equal(headRes.headers.get("content-length"), String("<h1>Hello</h1>".length));

      // Non-GET/HEAD rejected
      const postRes = await protocol.handleRequest(new Request(url, { method: "POST" }));
      assert.equal(postRes.status, 405);

      // Symlink escaping entry directory is rejected with 403
      const symlinkRes = await protocol.handleRequest(
        new Request(`goat2-local-preview://${token}/escape.txt`),
      );
      assert.equal(symlinkRes.status, 403);

      const symlinkDirRes = await protocol.handleRequest(
        new Request(`goat2-local-preview://${token}/outside-link/secret.txt`),
      );
      assert.equal(symlinkDirRes.status, 403);

      // Hidden dotfiles and dotdirs inside entry dir (e.g. .env, .git/config) are blocked as subresources with 403
      await writeFile(join(docsDir, ".env"), "SECRET_KEY=123", "utf8");
      await mkdir(join(docsDir, ".git"), { recursive: true });
      await writeFile(join(docsDir, ".git", "config"), "[core]", "utf8");
      const dotEnvRes = await protocol.handleRequest(
        new Request(`goat2-local-preview://${token}/.env`),
      );
      assert.equal(dotEnvRes.status, 403);
      const dotGitRes = await protocol.handleRequest(
        new Request(`goat2-local-preview://${token}/.git/config`),
      );
      assert.equal(dotGitRes.status, 403);

      // Encoded traversal, backslash, null byte, malformed percent encoding
      for (const [badPath, expectedStatus] of [
        ["/%2e%2e/outside/secret.txt", 403],
        ["/assets/%2e%2e/%2e%2e/outside/secret.txt", 403],
        ["/./index.html", 403],
        ["/assets%5capp.css", 400],
        ["/assets%00app.css", 400],
        ["/assets/%ZZ", 400],
      ] as const) {
        const res = await protocol.handleRequest({
          method: "GET",
          url: `goat2-local-preview://${token}${badPath}`,
        } as Request);
        assert.equal(res.status, expectedStatus, `Expected ${expectedStatus} for ${badPath}`);
      }

      // Literal dot segment before WHATWG URL normalization
      const literalDotDot = await protocol.handleRequest({
        method: "GET",
        url: `goat2-local-preview://${token}/../outside/secret.txt`,
      } as Request);
      assert.equal(literalDotDot.status, 403);

      // Opening an HTML file directly in homeDir forces exactFileOnly (siblings in ~ are blocked)
      const homeHtmlPath = join(outsideDir, "home-preview.html");
      await writeFile(homeHtmlPath, "<p>home</p>", "utf8");
      const homeGrant = await protocol.registerFile({
        filePath: "home-preview.html",
        workspaceRoot: outsideDir,
      });
      assert.equal((await protocol.handleRequest(new Request(homeGrant.url))).status, 200);
      assert.equal(
        (await protocol.handleRequest(new Request(`goat2-local-preview://${homeGrant.token}/secret.txt`))).status,
        403,
      );

      // Registering a file outside workspace fails with OUTSIDE_WORKSPACE
      await assert.rejects(
        () => protocol.registerFile({ filePath: secretPath, workspaceRoot: workspaceDir }),
        (err: unknown) => err instanceof LocalPreviewPathError && err.code === "OUTSIDE_WORKSPACE",
      );
      await assert.rejects(
        () => protocol.registerFile({ filePath: "docs/escape.txt", workspaceRoot: workspaceDir }),
        (err: unknown) => err instanceof LocalPreviewPathError && err.code === "OUTSIDE_WORKSPACE",
      );
    } finally {
      await rm(baseDir, { recursive: true, force: true });
    }
  });

  it("enforces exactFileOnly confinement for PDFs and standalone files without workspaceRoot", async () => {
    const baseDir = await mkdtemp(join(tmpdir(), "goat2-local-preview-exact-"));
    try {
      const workspaceDir = join(baseDir, "ws");
      await mkdir(workspaceDir, { recursive: true });
      const pdfPath = join(workspaceDir, "report 1.pdf");
      const siblingPath = join(workspaceDir, "sibling.txt");
      const htmlPath = join(workspaceDir, "standalone.html");
      await writeFile(pdfPath, "%PDF-1.7", "utf8");
      await writeFile(siblingPath, "should not be readable", "utf8");
      await writeFile(htmlPath, "<p>standalone</p>", "utf8");

      let counter = 10;
      const protocol = createLocalPreviewProtocol({
        randomToken: () => tokenFor(counter++),
      });

      // PDF inside workspace is still exactFileOnly
      const pdfGrant = await protocol.registerFile({
        filePath: "report 1.pdf#page=3",
        workspaceRoot: workspaceDir,
      });
      assert.equal(pdfGrant.url, `goat2-local-preview://${pdfGrant.token}/report%201.pdf#page=3`);

      const pdfRes = await protocol.handleRequest(new Request(pdfGrant.url));
      assert.equal(pdfRes.status, 200);
      assert.equal(pdfRes.headers.get("content-type"), "application/pdf");
      assert.equal(pdfRes.headers.get("content-disposition"), "inline");
      assert.equal(
        pdfRes.headers.get("content-security-policy"),
        "default-src 'none'; object-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'",
      );

      const siblingViaPdf = await protocol.handleRequest(
        new Request(`goat2-local-preview://${pdfGrant.token}/sibling.txt`),
      );
      assert.equal(siblingViaPdf.status, 403);

      // Standalone HTML (no workspaceRoot) requires absolute path and is exactFileOnly
      await assert.rejects(
        () => protocol.registerFile({ filePath: "standalone.html" }),
        (err: unknown) => err instanceof LocalPreviewPathError && err.code === "INVALID_PATH",
      );

      const standaloneGrant = await protocol.registerFile({ filePath: htmlPath });
      const standaloneRes = await protocol.handleRequest(new Request(standaloneGrant.url));
      assert.equal(standaloneRes.status, 200);
      const siblingViaStandalone = await protocol.handleRequest(
        new Request(`goat2-local-preview://${standaloneGrant.token}/sibling.txt`),
      );
      assert.equal(siblingViaStandalone.status, 403);
    } finally {
      await rm(baseDir, { recursive: true, force: true });
    }
  });

  it("enforces maxFileBytes, LRU maxGrants eviction, revocation, and session installation", async () => {
    const files = new Map<string, Uint8Array>([
      ["/tmp/a.pdf", new Uint8Array([1, 2, 3])],
      ["/tmp/b.pdf", new Uint8Array([4, 5, 6])],
      ["/tmp/c.pdf", new Uint8Array([7, 8, 9])],
      ["/tmp/big.pdf", new Uint8Array(20)],
    ]);
    let counter = 1;
    const protocol = createLocalPreviewProtocol({
      realpath: async (p) => {
        if (!files.has(p)) {
          const err = new Error("ENOENT") as NodeJS.ErrnoException;
          err.code = "ENOENT";
          throw err;
        }
        return p;
      },
      stat: async (p) => {
        const buf = files.get(p);
        if (!buf) {
          const err = new Error("ENOENT") as NodeJS.ErrnoException;
          err.code = "ENOENT";
          throw err;
        }
        return { isFile: () => true, size: buf.byteLength };
      },
      readFile: async (p) => {
        const buf = files.get(p);
        if (!buf) throw new Error("ENOENT");
        return buf;
      },
      randomToken: () => tokenFor(counter++),
      maxGrants: 2,
      maxFileBytes: 10,
    });

    const a = await protocol.registerFile({ filePath: "/tmp/a.pdf" });
    const b = await protocol.registerFile({ filePath: "/tmp/b.pdf" });
    // Touch `a` so `b` becomes LRU
    assert.equal((await protocol.handleRequest(new Request(a.url))).status, 200);

    const c = await protocol.registerFile({ filePath: "/tmp/c.pdf" });
    assert.equal(protocol.hasGrant(a.token), true);
    assert.equal(protocol.hasGrant(b.token), false);
    assert.equal(protocol.hasGrant(c.token), true);
    assert.equal((await protocol.handleRequest(new Request(b.url))).status, 404);

    // Oversized file returns 413
    const big = await protocol.registerFile({ filePath: "/tmp/big.pdf" });
    assert.equal((await protocol.handleRequest(new Request(big.url))).status, 413);

    // Revocation
    assert.equal(protocol.revoke(big.token), true);
    assert.equal(protocol.revoke(big.token), false);
    assert.equal((await protocol.handleRequest(new Request(big.url))).status, 404);

    protocol.revokeAll();
    assert.equal(protocol.hasGrant(c.token), false);

    // Session install/uninstall
    const registered = new Map<string, (req: Request) => Promise<Response>>();
    const uninstall = protocol.installOnSession({
      handle: (scheme, handler) => {
        registered.set(scheme, handler as (req: Request) => Promise<Response>);
      },
      unhandle: (scheme) => {
        registered.delete(scheme);
      },
    });
    assert.equal(registered.has(LOCAL_PREVIEW_SCHEME), true);
    const handler = registered.get(LOCAL_PREVIEW_SCHEME);
    assert.ok(handler);
    assert.equal((await handler(new Request(`goat2-local-preview://${tokenFor(99)}/x.pdf`))).status, 404);
    uninstall();
    assert.equal(registered.has(LOCAL_PREVIEW_SCHEME), false);
  });
});
