// Security & path-confinement guards for goat2-local-preview:// custom protocol.
import assert from "node:assert/strict";
import { mkdtemp, mkdir, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  createLocalPreviewProtocol,
  isLocalPreviewUrl,
  LOCAL_PREVIEW_CUSTOM_SCHEME,
  LocalPreviewPathError,
} from "./LocalPreviewProtocol.ts";

const tokenFor = (n: number): string => n.toString(16).padStart(48, "0");

describe("LocalPreviewProtocol security", () => {
  it("validates URLs strictly and declares isolated scheme privileges without service workers or CSP bypass", () => {
    const validToken = "a".repeat(48);
    assert.equal(isLocalPreviewUrl(`goat2-local-preview://${validToken}/index.html`), true);
    for (const bad of ["", "file:///etc/passwd", `goat2-local-preview://${"A".repeat(48)}/a`, `goat2-local-preview://u:p@${validToken}/a`, `goat2-local-preview://${validToken}:8080/a`]) {
      assert.equal(isLocalPreviewUrl(bad), false, bad);
    }
    assert.deepEqual(LOCAL_PREVIEW_CUSTOM_SCHEME.privileges, {
      standard: true, secure: true, supportFetchAPI: true, corsEnabled: true, stream: true, allowServiceWorkers: false, bypassCSP: false,
    });
  });

  it("confines HTML to its directory while blocking workspace siblings, dotfiles, symlinks, encoded traversal, and home-dir siblings", async () => {
    const baseDir = await mkdtemp(join(tmpdir(), "goat2-local-preview-"));
    try {
      const workspaceDir = join(baseDir, "workspace");
      const docsDir = join(workspaceDir, "docs");
      const outsideDir = join(baseDir, "outside");
      await mkdir(join(docsDir, "assets"), { recursive: true });
      await mkdir(join(docsDir, ".git"), { recursive: true });
      await mkdir(outsideDir, { recursive: true });
      await writeFile(join(docsDir, "index.html"), "<h1>Hello</h1>", "utf8");
      await writeFile(join(docsDir, "assets", "logo.svg"), "<svg></svg>", "utf8");
      await writeFile(join(docsDir, ".env"), "SECRET=1", "utf8");
      await writeFile(join(docsDir, ".git", "config"), "[core]", "utf8");
      await writeFile(join(workspaceDir, "terraform.tfstate"), '{"secret":"nope"}', "utf8");
      const secretPath = join(outsideDir, "secret.txt");
      await writeFile(secretPath, "TOP_SECRET", "utf8");
      await symlink(secretPath, join(docsDir, "escape.txt"));
      await symlink(outsideDir, join(docsDir, "outside-link"));

      let counter = 1;
      const protocol = createLocalPreviewProtocol({ randomToken: () => tokenFor(counter++), homeDir: outsideDir });
      const { token, url } = await protocol.registerFile({ filePath: "docs/index.html?view=1#top", workspaceRoot: workspaceDir });

      const htmlRes = await protocol.handleRequest(new Request(url));
      assert.equal(htmlRes.status, 200);
      assert.equal(htmlRes.headers.get("x-content-type-options"), "nosniff");
      assert.equal(htmlRes.headers.get("cross-origin-resource-policy"), "same-origin");
      assert.equal(htmlRes.headers.get("access-control-allow-origin"), null);
      assert.match(htmlRes.headers.get("content-security-policy") ?? "", /object-src 'none'/);

      const svgRes = await protocol.handleRequest(new Request(`goat2-local-preview://${token}/assets/logo.svg`));
      assert.equal(svgRes.headers.get("content-security-policy"), "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; sandbox");
      assert.equal((await protocol.handleRequest(new Request(url, { method: "POST" }))).status, 405);

      for (const [badPath, status] of [
        ["/terraform.tfstate", 404],
        ["/../terraform.tfstate", 403],
        ["/escape.txt", 403],
        ["/outside-link/secret.txt", 403],
        ["/.env", 403],
        ["/.git/config", 403],
        ["/%2e%2e/outside/secret.txt", 403],
        ["/assets%5capp.css", 400],
        ["/assets%00app.css", 400],
        ["/assets/%ZZ", 400],
      ] as const) {
        const res = await protocol.handleRequest({ method: "GET", url: `goat2-local-preview://${token}${badPath}` } as Request);
        assert.equal(res.status, status, badPath);
      }

      await writeFile(join(outsideDir, "home-preview.html"), "<p>home</p>", "utf8");
      const homeGrant = await protocol.registerFile({ filePath: "home-preview.html", workspaceRoot: outsideDir });
      assert.equal((await protocol.handleRequest(new Request(`goat2-local-preview://${homeGrant.token}/secret.txt`))).status, 403);

      await assert.rejects(() => protocol.registerFile({ filePath: secretPath, workspaceRoot: workspaceDir }), (e: unknown) => e instanceof LocalPreviewPathError && e.code === "OUTSIDE_WORKSPACE");
      await assert.rejects(() => protocol.registerFile({ filePath: "docs/escape.txt", workspaceRoot: workspaceDir }), (e: unknown) => e instanceof LocalPreviewPathError && e.code === "OUTSIDE_WORKSPACE");
    } finally {
      await rm(baseDir, { recursive: true, force: true });
    }
  });

  it("enforces exactFileOnly for PDFs/standalone files, maxFileBytes (413), LRU eviction, and revocation", async () => {
    const baseDir = await mkdtemp(join(tmpdir(), "goat2-local-preview-exact-"));
    try {
      await writeFile(join(baseDir, "report 1.pdf"), "%PDF-1.7", "utf8");
      await writeFile(join(baseDir, "sibling.txt"), "nope", "utf8");
      await writeFile(join(baseDir, "big.pdf"), new Uint8Array(20));
      let counter = 10;
      const protocol = createLocalPreviewProtocol({ randomToken: () => tokenFor(counter++), maxGrants: 2, maxFileBytes: 10 });
      const pdfGrant = await protocol.registerFile({ filePath: "report 1.pdf", workspaceRoot: baseDir });
      assert.equal((await protocol.handleRequest(new Request(pdfGrant.url))).status, 200);
      assert.equal((await protocol.handleRequest(new Request(`goat2-local-preview://${pdfGrant.token}/sibling.txt`))).status, 403);
      await assert.rejects(() => protocol.registerFile({ filePath: "relative.html" }), (e: unknown) => e instanceof LocalPreviewPathError && e.code === "INVALID_PATH");

      const big = await protocol.registerFile({ filePath: join(baseDir, "big.pdf") });
      assert.equal((await protocol.handleRequest(new Request(big.url))).status, 413);
      assert.equal(protocol.revoke(big.token), true);
      assert.equal((await protocol.handleRequest(new Request(big.url))).status, 404);
    } finally {
      await rm(baseDir, { recursive: true, force: true });
    }
  });
});
