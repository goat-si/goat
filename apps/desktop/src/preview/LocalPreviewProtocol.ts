// Isolated local file preview protocol (goat2-local-preview://<48-hex-token>/...).
// Serves approved local files (such as HTML and PDF previews) inside the preview webview
// session without ever granting file:// access, with per-grant realpath confinement and
// strict per-type CSP headers.
import { randomBytes } from "node:crypto";
import { rawFs } from "../updates/rawFs.ts";
const fsReadFile = rawFs.readFile.bind(rawFs);
const fsRealpath = rawFs.realpath.bind(rawFs);
const fsStat = rawFs.stat.bind(rawFs);
import { homedir } from "node:os";
import { basename, dirname, extname, isAbsolute, relative, resolve, sep } from "node:path";
import { LOCAL_PREVIEW_SCHEME, LOCAL_PREVIEW_TOKEN_PATTERN } from "./localPreviewScheme.ts";

// The scheme and its privileges live in localPreviewScheme.ts: main.ts registers them before ready from the boot chunk.
export { LOCAL_PREVIEW_CUSTOM_SCHEME, LOCAL_PREVIEW_SCHEME, LOCAL_PREVIEW_TOKEN_PATTERN } from "./localPreviewScheme.ts";

export type LocalPreviewPathErrorCode =
  | "INVALID_PATH"
  | "INVALID_WORKSPACE"
  | "NOT_FOUND"
  | "NOT_A_FILE"
  | "OUTSIDE_WORKSPACE";

export class LocalPreviewPathError extends Error {
  readonly code: LocalPreviewPathErrorCode;

  constructor(code: LocalPreviewPathErrorCode, message: string, cause?: unknown) {
    super(message, cause === undefined ? undefined : { cause });
    this.name = "LocalPreviewPathError";
    this.code = code;
  }
}

export interface LocalPreviewFileStat {
  isFile(): boolean;
  readonly size: number;
}

export interface LocalPreviewProtocolOptions {
  readonly realpath?: (path: string) => Promise<string>;
  readonly stat?: (path: string) => Promise<LocalPreviewFileStat>;
  readonly readFile?: (path: string) => Promise<Uint8Array>;
  readonly randomToken?: () => string;
  readonly homeDir?: string;
  readonly maxGrants?: number;
  readonly maxFileBytes?: number;
}

export interface RegisterLocalPreviewFileInput {
  readonly filePath: string;
  readonly workspaceRoot?: string | null | undefined;
}

export interface RegisterLocalPreviewFileResult {
  readonly token: string;
  readonly url: string;
}

export interface LocalPreviewProtocol {
  readonly registerFile: (input: RegisterLocalPreviewFileInput) => Promise<RegisterLocalPreviewFileResult>;
  readonly handleRequest: (request: Request) => Promise<Response>;
  readonly revoke: (token: string) => boolean;
  readonly revokeAll: () => void;
  readonly hasGrant: (token: string) => boolean;
  readonly installOnSession: (protocolHost: Pick<Electron.Protocol, "handle" | "unhandle">) => () => void;
}

interface LocalPreviewGrant {
  readonly rootDir: string;
  readonly realFilePath: string;
  readonly exactFileOnly: boolean;
}

const DEFAULT_MAX_GRANTS = 128;
const DEFAULT_MAX_FILE_BYTES = 100 * 1024 * 1024;
const CONTROL_CHAR_PATTERN = /[\u0000-\u001f\u007f]/u;

const HTML_CSP =
  "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob:; connect-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'self'; form-action 'none'";
const PDF_CSP =
  "default-src 'none'; object-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'";
const SVG_CSP =
  "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; sandbox";
const DEFAULT_CSP = "default-src 'none'; frame-ancestors 'none'";

const MIME_TYPES: Readonly<Record<string, string>> = {
  ".html": "text/html; charset=utf-8",
  ".htm": "text/html; charset=utf-8",
  ".pdf": "application/pdf",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".gif": "image/gif",
  ".webp": "image/webp",
  ".ico": "image/x-icon",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
  ".otf": "font/otf",
  ".txt": "text/plain; charset=utf-8",
  ".md": "text/markdown; charset=utf-8",
  ".xml": "application/xml; charset=utf-8",
  ".mp4": "video/mp4",
  ".webm": "video/webm",
  ".mp3": "audio/mpeg",
  ".wav": "audio/wav",
  ".wasm": "application/wasm",
  ".map": "application/json; charset=utf-8",
};

export function isLocalPreviewUrl(rawUrl: string): boolean {
  if (typeof rawUrl !== "string" || rawUrl.length === 0) return false;
  try {
    const parsed = new URL(rawUrl);
    return (
      parsed.protocol === `${LOCAL_PREVIEW_SCHEME}:` &&
      LOCAL_PREVIEW_TOKEN_PATTERN.test(parsed.hostname) &&
      parsed.username === "" &&
      parsed.password === "" &&
      parsed.port === ""
    );
  } catch {
    return false;
  }
}

function isStrictlyInsideDir(target: string, dir: string): boolean {
  const prefix = dir.endsWith(sep) ? dir : `${dir}${sep}`;
  return target.length > prefix.length && target.startsWith(prefix);
}

function splitPathAndSuffix(rawInput: string): { readonly fsPath: string; readonly suffix: string } {
  const queryIndex = rawInput.indexOf("?");
  const hashIndex = rawInput.indexOf("#");
  let suffixStart = -1;
  if (queryIndex !== -1 && hashIndex !== -1) suffixStart = Math.min(queryIndex, hashIndex);
  else if (queryIndex !== -1) suffixStart = queryIndex;
  else if (hashIndex !== -1) suffixStart = hashIndex;
  if (suffixStart === -1) {
    return { fsPath: rawInput.trim(), suffix: "" };
  }
  return {
    fsPath: rawInput.slice(0, suffixStart).trim(),
    suffix: rawInput.slice(suffixStart),
  };
}

function rawUrlPathPortion(rawUrl: string): string | null {
  const schemePrefix = `${LOCAL_PREVIEW_SCHEME}://`;
  if (!rawUrl.toLowerCase().startsWith(schemePrefix)) return null;
  const afterAuthorityStart = rawUrl.indexOf("/", schemePrefix.length);
  if (afterAuthorityStart === -1) return "";
  const queryIndex = rawUrl.indexOf("?", afterAuthorityStart);
  const hashIndex = rawUrl.indexOf("#", afterAuthorityStart);
  let end = rawUrl.length;
  if (queryIndex !== -1) end = Math.min(end, queryIndex);
  if (hashIndex !== -1) end = Math.min(end, hashIndex);
  return rawUrl.slice(afterAuthorityStart, end);
}

function hasDotSegment(pathname: string): boolean {
  return pathname.split("/").some((segment) => segment === "." || segment === "..");
}

function contentSecurityPolicyFor(ext: string): string {
  if (ext === ".html" || ext === ".htm") return HTML_CSP;
  if (ext === ".pdf") return PDF_CSP;
  if (ext === ".svg") return SVG_CSP;
  return DEFAULT_CSP;
}

function errorCodeOf(error: unknown): string | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const code = (error as { readonly code?: unknown }).code;
  return typeof code === "string" ? code : undefined;
}

export function createLocalPreviewProtocol(options: LocalPreviewProtocolOptions = {}): LocalPreviewProtocol {
  const realpathFn = options.realpath ?? fsRealpath;
  const statFn = options.stat ?? fsStat;
  const readFileFn = options.readFile ?? fsReadFile;
  const randomTokenFn = options.randomToken ?? (() => randomBytes(24).toString("hex"));
  const configuredHomeDir = options.homeDir ?? homedir();
  const maxGrants = Math.max(1, options.maxGrants ?? DEFAULT_MAX_GRANTS);
  const maxFileBytes = Math.max(1, options.maxFileBytes ?? DEFAULT_MAX_FILE_BYTES);

  const grants = new Map<string, LocalPreviewGrant>();

  const isBroadRootDir = async (dir: string): Promise<boolean> => {
    if (dirname(dir) === dir) return true;
    const resolvedHome = resolve(configuredHomeDir);
    if (dir === resolvedHome) return true;
    try {
      const realHome = await realpathFn(resolvedHome);
      if (dir === realHome) return true;
    } catch {
      // Unresolvable home dir; fall back to lexical comparison above.
    }
    return false;
  };

  const registerFile = async (input: RegisterLocalPreviewFileInput): Promise<RegisterLocalPreviewFileResult> => {
    if (typeof input.filePath !== "string" || input.filePath.includes("\0")) {
      throw new LocalPreviewPathError("INVALID_PATH", "File path must be a valid non-empty string.");
    }
    const trimmedInput = input.filePath.trim();
    if (trimmedInput.length === 0) {
      throw new LocalPreviewPathError("INVALID_PATH", "File path must not be empty.");
    }
    const { fsPath, suffix } = splitPathAndSuffix(trimmedInput);
    if (fsPath.length === 0) {
      throw new LocalPreviewPathError("INVALID_PATH", "File path must not be empty.");
    }

    let realWorkspaceRoot: string | null = null;
    if (input.workspaceRoot !== undefined && input.workspaceRoot !== null) {
      if (typeof input.workspaceRoot !== "string" || input.workspaceRoot.includes("\0")) {
        throw new LocalPreviewPathError("INVALID_WORKSPACE", "Workspace root must be a valid path.");
      }
      const trimmedWorkspace = input.workspaceRoot.trim();
      if (trimmedWorkspace.length > 0) {
        if (!isAbsolute(trimmedWorkspace)) {
          throw new LocalPreviewPathError("INVALID_WORKSPACE", "Workspace root must be an absolute path.");
        }
        try {
          realWorkspaceRoot = await realpathFn(trimmedWorkspace);
        } catch (cause) {
          throw new LocalPreviewPathError("INVALID_WORKSPACE", "Workspace root could not be resolved.", cause);
        }
      }
    }

    let candidatePath: string;
    if (realWorkspaceRoot !== null) {
      candidatePath = isAbsolute(fsPath) ? resolve(fsPath) : resolve(realWorkspaceRoot, fsPath);
    } else {
      if (!isAbsolute(fsPath)) {
        throw new LocalPreviewPathError(
          "INVALID_PATH",
          "File path must be absolute when workspaceRoot is not provided.",
        );
      }
      candidatePath = resolve(fsPath);
    }

    let realFilePath: string;
    try {
      realFilePath = await realpathFn(candidatePath);
    } catch (cause) {
      throw new LocalPreviewPathError("NOT_FOUND", "Target file could not be resolved.", cause);
    }

    let fileStat: LocalPreviewFileStat;
    try {
      fileStat = await statFn(realFilePath);
    } catch (cause) {
      throw new LocalPreviewPathError("NOT_FOUND", "Target file could not be inspected.", cause);
    }
    if (!fileStat.isFile()) {
      throw new LocalPreviewPathError("NOT_A_FILE", "Target path is not a regular file.");
    }

    if (realWorkspaceRoot !== null && !isStrictlyInsideDir(realFilePath, realWorkspaceRoot)) {
      throw new LocalPreviewPathError(
        "OUTSIDE_WORKSPACE",
        "Target file resolves outside the workspace root.",
      );
    }

    const ext = extname(realFilePath).toLowerCase();
    const isHtml = ext === ".html" || ext === ".htm";
    const entryDir = dirname(realFilePath);
    // Scope HTML subresource access to the entry file's own directory (never the entire workspace
    // root, filesystem root, or home directory), while keeping non-HTML and standalone files exact-file only.
    const allowDirSubresources =
      realWorkspaceRoot !== null && isHtml && !(await isBroadRootDir(entryDir));
    const rootDir = entryDir;
    const exactFileOnly = !allowDirSubresources;
    const entryPathname = `/${encodeURIComponent(basename(realFilePath))}`;

    const token = randomTokenFn();
    if (!LOCAL_PREVIEW_TOKEN_PATTERN.test(token)) {
      throw new Error("Local preview token generator produced an invalid token.");
    }

    if (grants.has(token)) {
      grants.delete(token);
    } else {
      while (grants.size >= maxGrants) {
        const oldest = grants.keys().next().value;
        if (oldest === undefined) break;
        grants.delete(oldest);
      }
    }
    grants.set(token, { rootDir, realFilePath, exactFileOnly });

    const entryUrl = new URL(`${LOCAL_PREVIEW_SCHEME}://${token}${entryPathname}`);
    if (suffix.length > 0 && !CONTROL_CHAR_PATTERN.test(suffix)) {
      const hashPos = suffix.indexOf("#");
      const queryPart = hashPos === -1 ? suffix : suffix.slice(0, hashPos);
      const hashPart = hashPos === -1 ? "" : suffix.slice(hashPos);
      if (queryPart.startsWith("?")) entryUrl.search = queryPart;
      if (hashPart.startsWith("#")) entryUrl.hash = hashPart;
    }

    return { token, url: entryUrl.href };
  };

  const handleRequest = async (request: Request): Promise<Response> => {
    const method = request.method.toUpperCase();
    if (method !== "GET" && method !== "HEAD") {
      return new Response(null, { status: 405 });
    }

    const rawBeforeNormalize = rawUrlPathPortion(request.url);

    let parsed: URL;
    try {
      parsed = new URL(request.url);
    } catch {
      return new Response(null, { status: 400 });
    }

    if (
      parsed.protocol !== `${LOCAL_PREVIEW_SCHEME}:` ||
      parsed.username !== "" ||
      parsed.password !== "" ||
      parsed.port !== ""
    ) {
      return new Response(null, { status: 400 });
    }

    const token = parsed.hostname;
    if (!LOCAL_PREVIEW_TOKEN_PATTERN.test(token)) {
      return new Response(null, { status: 404 });
    }

    const grant = grants.get(token);
    if (grant === undefined) {
      return new Response(null, { status: 404 });
    }
    // LRU touch on access.
    grants.delete(token);
    grants.set(token, grant);

    if (rawBeforeNormalize !== null) {
      if (rawBeforeNormalize.includes("\0") || rawBeforeNormalize.includes("\\")) {
        return new Response(null, { status: 400 });
      }
      if (hasDotSegment(rawBeforeNormalize)) {
        return new Response(null, { status: 403 });
      }
      let decodedRawBeforeNormalize: string;
      try {
        decodedRawBeforeNormalize = decodeURIComponent(rawBeforeNormalize);
      } catch {
        return new Response(null, { status: 400 });
      }
      if (decodedRawBeforeNormalize.includes("\0") || decodedRawBeforeNormalize.includes("\\")) {
        return new Response(null, { status: 400 });
      }
      if (hasDotSegment(decodedRawBeforeNormalize)) {
        return new Response(null, { status: 403 });
      }
    }

    const rawPathname = parsed.pathname;
    if (rawPathname.includes("\0") || rawPathname.includes("\\")) {
      return new Response(null, { status: 400 });
    }
    if (hasDotSegment(rawPathname)) {
      return new Response(null, { status: 403 });
    }

    let decodedPathname: string;
    try {
      decodedPathname = decodeURIComponent(rawPathname);
    } catch {
      return new Response(null, { status: 400 });
    }
    if (decodedPathname.includes("\0") || decodedPathname.includes("\\")) {
      return new Response(null, { status: 400 });
    }
    if (hasDotSegment(decodedPathname)) {
      return new Response(null, { status: 403 });
    }

    const relativePath = decodedPathname.replace(/^\/+/u, "");
    if (relativePath.length === 0) {
      return new Response(null, { status: 404 });
    }

    const segments = relativePath.split("/").filter((segment) => segment.length > 0);
    if (segments.length === 0) {
      return new Response(null, { status: 404 });
    }
    const resolvedTarget = resolve(grant.rootDir, ...segments);
    if (resolvedTarget !== grant.rootDir && !isStrictlyInsideDir(resolvedTarget, grant.rootDir)) {
      return new Response(null, { status: 403 });
    }

    let realTarget: string;
    try {
      realTarget = await realpathFn(resolvedTarget);
    } catch (error) {
      const code = errorCodeOf(error);
      return new Response(null, { status: code === "ENOENT" || code === "ENOTDIR" ? 404 : 403 });
    }

    if (grant.exactFileOnly) {
      if (realTarget !== grant.realFilePath) {
        return new Response(null, { status: 403 });
      }
    } else {
      if (!isStrictlyInsideDir(realTarget, grant.rootDir)) {
        return new Response(null, { status: 403 });
      }
      // Block subresource access to hidden dotfiles/dotdirs (e.g. .env, .git/config, .npmrc)
      // while still permitting the explicitly opened entry file itself.
      if (realTarget !== grant.realFilePath) {
        const relTarget = relative(grant.rootDir, realTarget);
        if (relTarget.split(sep).some((segment) => segment.startsWith("."))) {
          return new Response(null, { status: 403 });
        }
      }
    }

    let fileStat: LocalPreviewFileStat;
    try {
      fileStat = await statFn(realTarget);
    } catch (error) {
      const code = errorCodeOf(error);
      return new Response(null, { status: code === "ENOENT" || code === "ENOTDIR" ? 404 : 403 });
    }
    if (!fileStat.isFile()) {
      return new Response(null, { status: 404 });
    }
    if (fileStat.size > maxFileBytes) {
      return new Response(null, { status: 413 });
    }

    let body: Uint8Array<ArrayBuffer> | null = null;
    let contentLength = fileStat.size;
    if (method === "GET") {
      let bytes: Uint8Array;
      try {
        bytes = await readFileFn(realTarget);
      } catch (error) {
        const code = errorCodeOf(error);
        return new Response(null, { status: code === "ENOENT" || code === "ENOTDIR" ? 404 : 403 });
      }
      if (bytes.byteLength > maxFileBytes) {
        return new Response(null, { status: 413 });
      }
      body = new Uint8Array(bytes);
      contentLength = body.byteLength;
    }

    const ext = extname(realTarget).toLowerCase();
    const headers = new Headers({
      "Content-Type": MIME_TYPES[ext] ?? "application/octet-stream",
      "Content-Length": String(contentLength),
      "X-Content-Type-Options": "nosniff",
      "Cross-Origin-Resource-Policy": "same-origin",
      "Referrer-Policy": "no-referrer",
      "Cache-Control": "no-store",
      "Content-Security-Policy": contentSecurityPolicyFor(ext),
    });
    if (ext === ".pdf") {
      headers.set("Content-Disposition", "inline");
    }

    return new Response(body, { status: 200, headers });
  };

  const revoke = (token: string): boolean => grants.delete(token);
  const revokeAll = (): void => {
    grants.clear();
  };
  const hasGrant = (token: string): boolean => grants.has(token);

  const installOnSession = (protocolHost: Pick<Electron.Protocol, "handle" | "unhandle">): (() => void) => {
    protocolHost.handle(LOCAL_PREVIEW_SCHEME, (request) => handleRequest(request));
    let installed = true;
    return () => {
      if (!installed) return;
      installed = false;
      protocolHost.unhandle(LOCAL_PREVIEW_SCHEME);
    };
  };

  return {
    registerFile,
    handleRequest,
    revoke,
    revokeAll,
    hasGrant,
    installOnSession,
  };
}
