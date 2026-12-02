// @effect-diagnostics nodeBuiltinImport:off globalFetch:off -- benchmark client using the public OAuth and MCP endpoints.
import * as NodeCrypto from "node:crypto";

const jsonPost = (body: unknown, headers: Record<string, string> = {}) => ({
  method: "POST",
  headers: { "content-type": "application/json", ...headers },
  body: JSON.stringify(body),
  signal: AbortSignal.timeout(30_000),
});

export async function makeMcpLoad(origin: string, credential: string) {
  const request = async (path: string, init: RequestInit) => {
    const response = await fetch(`${origin}${path}`, init);
    if (!response.ok) throw new Error(`Benchmark MCP ${path} returned ${response.status}`);
    return response;
  };
  const browser = await request("/api/auth/browser-session", jsonPost({ credential }));
  const cookie = browser.headers.get("set-cookie")?.split(";")[0];
  if (!cookie) throw new Error("Benchmark browser session has no cookie");
  const redirectUri = "http://localhost:51234/callback";
  const registration = await request(
    "/oauth/mcp/register",
    jsonPost({
      client_name: "GOAT benchmark",
      redirect_uris: [redirectUri],
      grant_types: ["authorization_code"],
      token_endpoint_auth_method: "none",
    }),
  );
  const { client_id } = (await registration.json()) as { client_id: string };
  const verifier = NodeCrypto.randomBytes(32).toString("base64url");
  const authorization = {
    response_type: "code",
    client_id,
    redirect_uri: redirectUri,
    code_challenge: NodeCrypto.createHash("sha256").update(verifier).digest("base64url"),
    code_challenge_method: "S256",
    resource: `${origin}/mcp`,
  };
  const approval = await request("/oauth/mcp/approval", jsonPost(authorization, { cookie }));
  const { csrfToken } = (await approval.json()) as { csrfToken?: string };
  if (!csrfToken) throw new Error("Benchmark browser session cannot approve an MCP client");
  const decision = await request(
    "/oauth/mcp/decision",
    jsonPost(
      {
        authorization,
        decision: { _tag: "browser-session", access: "read-only", csrfToken },
      },
      { cookie },
    ),
  );
  const { redirectTo } = (await decision.json()) as { redirectTo: string };
  const code = new URL(redirectTo).searchParams.get("code");
  if (!code) throw new Error("Benchmark MCP authorization did not return a code");
  const tokenResponse = await request("/oauth/mcp/token", {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "authorization_code",
      code,
      redirect_uri: redirectUri,
      client_id,
      code_verifier: verifier,
      resource: `${origin}/mcp`,
    }),
    signal: AbortSignal.timeout(30_000),
  });
  const { access_token } = (await tokenResponse.json()) as { access_token: string };
  let session: string | null = null;
  let id = 0;
  const call = async (method: string, params: object) => {
    const response = await request(
      "/mcp",
      jsonPost(
        { jsonrpc: "2.0", id: ++id, method, params },
        {
          accept: "application/json, text/event-stream",
          authorization: `Bearer ${access_token}`,
          ...(session ? { "mcp-session-id": session, "mcp-protocol-version": "2025-06-18" } : {}),
        },
      ),
    );
    session ??= response.headers.get("mcp-session-id");
    const body = await response.text();
    const data =
      body
        .split(/\r?\n/)
        .find((line) => line.startsWith("data:"))
        ?.slice(5) ?? body;
    const result = JSON.parse(data) as {
      error?: unknown;
      result?: { isError?: boolean; structuredContent?: { status?: string } };
    };
    if (
      !result.result ||
      result.error ||
      result.result?.isError ||
      result.result?.structuredContent?.status === "error"
    )
      throw new Error(`Benchmark MCP ${method} failed`);
    return result;
  };
  await call("initialize", {
    protocolVersion: "2025-06-18",
    capabilities: {},
    clientInfo: { name: "goat-benchmark", version: "1" },
  });
  if (!session) throw new Error("Benchmark MCP initialization returned no session");
  return () =>
    call("tools/call", { name: "goat_thread_list", arguments: { allProjects: true, limit: 100 } });
}
