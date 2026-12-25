import { ACCOUNT_NOT_DELETED_SQL, insertUnlessAccountDeleted } from "./accountDeletion.ts";
import { authenticateHostRequest, validAccountId, type AuthRuntime } from "./auth.ts";
import {
  base64UrlEncode,
  constantTimeEqualText,
  findDuplicateQueryParam,
  hexEncode,
  hmacSha256,
  isRecord,
  jsonResponse,
  parseJsonBody,
  randomBase64Url,
  readStringField,
  sha256Base64Url,
} from "./crypto.ts";
import {
  bridgePublicOrigin,
  buildCallbackResponse,
  claimChannelBinding,
  consumeNonceAtomically,
  parseOAuthInitInput,
  rejectClientSuppliedScope,
  requireStateSecret,
  signOuterState,
  validateCallbackTarget,
  verifyOuterState,
  verifyTelegramDeepLinkNonce,
  type OuterOAuthState,
} from "./oauthState.ts";
import {
  DISCORD_MANAGED_BOT_PERMISSIONS,
  registerDiscordGuildCommands,
} from "./discordCommands.ts";
import { BridgeError, type ChannelBindingRow, type Env, type VerifiedHostIdentity } from "./types.ts";

export {
  claimChannelBinding,
  consumeNonceAtomically,
  validateCallbackTarget,
  verifyTelegramDeepLinkNonce,
};

const OAUTH_STATE_TTL_SECS = 600;
const OAUTH_HANDOFF_TTL_SECS = 300;
const DEEPLINK_TTL_SECS = 600;
const MAX_CONTROL_BODY_BYTES = 16 * 1024;

/** The provider callback's signed outer state, verified (signature, platform, expiry) before anything else is read. */
async function verifyCallbackState(
  url: URL,
  stateSecret: string,
  platform: "slack" | "discord",
  nowSec: number,
): Promise<OuterOAuthState> {
  const stateParam = url.searchParams.get("state") ?? "";
  if (stateParam.length === 0) {
    throw new BridgeError(400, "missing_oauth_params", "Missing state or code parameter");
  }
  return verifyOuterState(stateSecret, stateParam, platform, nowSec);
}

export async function handleSlackOAuthInit(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const identity = await authenticateHostRequest(request, env, runtime);
  const stateSecret = requireStateSecret(env);
  const clientId = env.SLACK_CLIENT_ID?.trim() ?? "";
  if (clientId.length === 0) {
    throw new BridgeError(503, "slack_unconfigured", "SLACK_CLIENT_ID is not configured");
  }

  const rawBody = await parseJsonBody<unknown>(request, MAX_CONTROL_BODY_BYTES);
  const { connectionId, hostState, callbackTarget } = parseOAuthInitInput(rawBody);
  const nowSec = runtime.nowSec();
  const stateJti = randomBase64Url(18);
  const hostStateHash = await sha256Base64Url(hostState);
  const exp = nowSec + OAUTH_STATE_TTL_SECS;

  const outerState = await signOuterState(stateSecret, {
    jti: stateJti,
    platform: "slack",
    accountId: identity.accountId,
    hostNodeId: identity.nodeId,
    connectionId,
    hostStateHash,
    callbackTarget: callbackTarget.raw,
    exp,
  });

  const redirectUri = `${bridgePublicOrigin(env)}/v1/channels/slack/oauth/callback`;
  const authUrl = new URL("https://slack.com/oauth/v2/authorize");
  authUrl.searchParams.set("client_id", clientId);
  authUrl.searchParams.set(
    "scope",
    "app_mentions:read,channels:history,channels:join,channels:read,chat:write,commands,files:read,files:write,groups:history,groups:read,im:history,im:read,im:write,mpim:history,mpim:read,reactions:write,users:read,users:read.email",
  );
  authUrl.searchParams.set("redirect_uri", redirectUri);
  authUrl.searchParams.set("state", outerState);

  return jsonResponse({
    authorizeUrl: authUrl.toString(),
    stateJti,
    expiresAt: exp,
  });
}

export async function handleSlackOAuthCallback(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const url = new URL(request.url);
  const dup = findDuplicateQueryParam(url, ["state", "code", "error", "handoff"]);
  if (dup !== null) {
    throw new BridgeError(400, "duplicate_query_param", `Duplicate query parameter '${dup}'`);
  }

  const stateSecret = requireStateSecret(env);
  const clientId = env.SLACK_CLIENT_ID?.trim() ?? "";
  const clientSecret = env.SLACK_CLIENT_SECRET?.trim() ?? "";
  if (clientId.length === 0 || clientSecret.length === 0) {
    throw new BridgeError(503, "slack_unconfigured", "Slack OAuth credentials are not configured");
  }

  // The signed state is checked before a provider error is believed (#5554): a forged error callback is a state
  // failure, never a cancellation of someone's in-progress sign-in.
  const nowSec = runtime.nowSec();
  const state = await verifyCallbackState(url, stateSecret, "slack", nowSec);
  const oauthError = url.searchParams.get("error");
  if (oauthError !== null && oauthError.length > 0) {
    throw new BridgeError(400, "oauth_denied", `Slack OAuth returned error: ${oauthError}`);
  }
  const code = url.searchParams.get("code") ?? "";
  if (code.length === 0) {
    throw new BridgeError(400, "missing_oauth_params", "Missing state or code parameter");
  }
  const target = validateCallbackTarget(state.callbackTarget);

  const fresh = await consumeNonceAtomically(
    env.DB,
    `oauth-state:${state.jti}`,
    "slack_oauth_state",
    state.exp,
    nowSec,
  );
  if (!fresh) {
    throw new BridgeError(409, "state_replayed", "OAuth state has already been consumed");
  }

  const redirectUri = `${bridgePublicOrigin(env)}/v1/channels/slack/oauth/callback`;
  const form = new URLSearchParams({
    client_id: clientId,
    client_secret: clientSecret,
    code,
    redirect_uri: redirectUri,
  });
  const tokenResp = await runtime.fetch("https://slack.com/api/oauth.v2.access", {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: form.toString(),
  });
  if (!tokenResp.ok) {
    throw new BridgeError(502, "slack_oauth_exchange_failed", "Slack token exchange failed");
  }
  const tokenJson: unknown = await tokenResp.json();
  if (!isRecord(tokenJson) || tokenJson["ok"] !== true) {
    throw new BridgeError(502, "slack_oauth_exchange_failed", "Slack oauth.v2.access rejected code");
  }

  const teamObj = isRecord(tokenJson["team"]) ? tokenJson["team"] : null;
  const teamId = teamObj !== null ? readStringField(teamObj, "id")?.trim() ?? "" : "";
  const teamName = teamObj !== null ? readStringField(teamObj, "name")?.trim() ?? "" : "";
  const botToken = readStringField(tokenJson, "access_token")?.trim() ?? "";
  const refreshToken = readStringField(tokenJson, "refresh_token")?.trim();
  const botUserId = readStringField(tokenJson, "bot_user_id")?.trim() ?? "";
  const authedUserObj = isRecord(tokenJson["authed_user"]) ? tokenJson["authed_user"] : null;
  const authedUserId = authedUserObj !== null ? readStringField(authedUserObj, "id")?.trim() : undefined;
  const scope = readStringField(tokenJson, "scope")?.trim() ?? "";

  if (teamId.length === 0 || botToken.length === 0) {
    throw new BridgeError(502, "slack_oauth_exchange_failed", "Slack response missing team.id or access_token");
  }

  // The first authorization has no team until Slack verifies it. Store the same
  // per-team connection ID the host uses for both events and the OAuth handoff.
  const connectionId = state.connectionId === "slack-oauth" ? `slack-${teamId}` : state.connectionId;
  if (/^slack-T[A-Z0-9]+$/.test(connectionId) && connectionId !== `slack-${teamId}`) {
    throw new BridgeError(409, "workspace_mismatch", "Re-authorize the original Slack workspace or add a new connection");
  }
  const binding = await claimChannelBinding(
    env.DB,
    "slack",
    teamId,
    state.accountId,
    state.hostNodeId,
    connectionId,
    nowSec,
  );

  const handoffCode = randomBase64Url(24);
  const handoffExp = nowSec + OAUTH_HANDOFF_TTL_SECS;
  const handoffPayload = {
    platform: "slack",
    connectionId,
    teamId,
    teamName,
    botUserId,
    ...(authedUserId !== undefined && authedUserId.length > 0 ? { authedUserId } : {}),
    scope,
    botToken,
    ...(refreshToken !== undefined && refreshToken.length > 0 ? { refreshToken } : {}),
    bindingVersion: binding.version,
  };

  await insertUnlessAccountDeleted(
    env.DB.prepare(
      "INSERT INTO pending_oauth " +
        "(handoff_code, kind, platform, account_id, host_node_id, connection_id, host_state_hash, external_scope_id, payload_json, expires_at, created_at) " +
        `SELECT ?, 'handoff', 'slack', ?, ?, ?, ?, ?, ?, ?, ? WHERE ${ACCOUNT_NOT_DELETED_SQL}`,
    )
      .bind(
        handoffCode,
        state.accountId,
        state.hostNodeId,
        connectionId,
        state.hostStateHash,
        teamId,
        JSON.stringify(handoffPayload),
        handoffExp,
        nowSec,
        state.accountId,
      ),
  );

  return buildCallbackResponse(target, "slack", handoffCode, state.jti);
}

export async function handleDiscordOAuthInit(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const identity = await authenticateHostRequest(request, env, runtime);
  const stateSecret = requireStateSecret(env);
  const clientId = env.DISCORD_CLIENT_ID?.trim() ?? "";
  if (clientId.length === 0) {
    throw new BridgeError(503, "discord_unconfigured", "DISCORD_CLIENT_ID is not configured");
  }

  const rawBody = await parseJsonBody<unknown>(request, MAX_CONTROL_BODY_BYTES);
  const { connectionId, hostState, callbackTarget } = parseOAuthInitInput(rawBody);
  const nowSec = runtime.nowSec();
  const stateJti = randomBase64Url(18);
  const hostStateHash = await sha256Base64Url(hostState);
  const pkceVerifier = randomBase64Url(32);
  const pkceChallenge = await sha256Base64Url(pkceVerifier);
  const exp = nowSec + OAUTH_STATE_TTL_SECS;

  await insertUnlessAccountDeleted(
    env.DB.prepare(
      "INSERT INTO pending_oauth " +
        "(handoff_code, kind, platform, account_id, host_node_id, connection_id, host_state_hash, external_scope_id, payload_json, expires_at, created_at) " +
        `SELECT ?, 'pkce', 'discord', ?, ?, ?, ?, '', ?, ?, ? WHERE ${ACCOUNT_NOT_DELETED_SQL}`,
    )
      .bind(
        `pkce:${stateJti}`,
        identity.accountId,
        identity.nodeId,
        connectionId,
        hostStateHash,
        JSON.stringify({ codeVerifier: pkceVerifier }),
        exp,
        nowSec,
        identity.accountId,
      ),
  );

  const outerState = await signOuterState(stateSecret, {
    jti: stateJti,
    platform: "discord",
    accountId: identity.accountId,
    hostNodeId: identity.nodeId,
    connectionId,
    hostStateHash,
    callbackTarget: callbackTarget.raw,
    exp,
  });

  const redirectUri = `${bridgePublicOrigin(env)}/v1/channels/discord/oauth/callback`;
  const authUrl = new URL("https://discord.com/oauth2/authorize");
  authUrl.searchParams.set("client_id", clientId);
  authUrl.searchParams.set("response_type", "code");
  authUrl.searchParams.set("scope", "bot applications.commands identify");
  authUrl.searchParams.set("permissions", DISCORD_MANAGED_BOT_PERMISSIONS);
  authUrl.searchParams.set("integration_type", "0");
  authUrl.searchParams.set("redirect_uri", redirectUri);
  authUrl.searchParams.set("state", outerState);
  authUrl.searchParams.set("code_challenge", pkceChallenge);
  authUrl.searchParams.set("code_challenge_method", "S256");

  return jsonResponse({
    authorizeUrl: authUrl.toString(),
    stateJti,
    expiresAt: exp,
  });
}

export async function handleDiscordOAuthCallback(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const url = new URL(request.url);
  const dup = findDuplicateQueryParam(url, ["state", "code", "error", "handoff", "guild_id"]);
  if (dup !== null) {
    throw new BridgeError(400, "duplicate_query_param", `Duplicate query parameter '${dup}'`);
  }

  const stateSecret = requireStateSecret(env);
  const clientId = env.DISCORD_CLIENT_ID?.trim() ?? "";
  const clientSecret = env.DISCORD_CLIENT_SECRET?.trim() ?? "";
  if (clientId.length === 0 || clientSecret.length === 0) {
    throw new BridgeError(503, "discord_unconfigured", "Discord OAuth credentials are not configured");
  }

  const nowSec = runtime.nowSec();
  const state = await verifyCallbackState(url, stateSecret, "discord", nowSec);
  const oauthError = url.searchParams.get("error");
  if (oauthError !== null && oauthError.length > 0) {
    throw new BridgeError(400, "oauth_denied", `Discord OAuth returned error: ${oauthError}`);
  }
  const code = url.searchParams.get("code") ?? "";
  if (code.length === 0) {
    throw new BridgeError(400, "missing_oauth_params", "Missing state or code parameter");
  }
  const target = validateCallbackTarget(state.callbackTarget);

  const fresh = await consumeNonceAtomically(
    env.DB,
    `oauth-state:${state.jti}`,
    "discord_oauth_state",
    state.exp,
    nowSec,
  );
  if (!fresh) {
    throw new BridgeError(409, "state_replayed", "OAuth state has already been consumed");
  }

  const pkceKey = `pkce:${state.jti}`;
  const pkceRow = await env.DB.prepare(
    "SELECT payload_json FROM pending_oauth WHERE handoff_code = ? AND kind = 'pkce' AND expires_at > ?",
  )
    .bind(pkceKey, nowSec)
    .first<{ readonly payload_json: string }>();
  await env.DB.prepare("DELETE FROM pending_oauth WHERE handoff_code = ? AND kind = 'pkce'")
    .bind(pkceKey)
    .run();

  if (pkceRow === null) {
    throw new BridgeError(400, "missing_pkce_verifier", "Missing or expired PKCE transaction");
  }
  let codeVerifier = "";
  try {
    const parsedPkce: unknown = JSON.parse(pkceRow.payload_json);
    if (isRecord(parsedPkce)) {
      codeVerifier = readStringField(parsedPkce, "codeVerifier") ?? "";
    }
  } catch {
    codeVerifier = "";
  }
  if (codeVerifier.length === 0) {
    throw new BridgeError(400, "missing_pkce_verifier", "Corrupt PKCE transaction");
  }

  const redirectUri = `${bridgePublicOrigin(env)}/v1/channels/discord/oauth/callback`;
  const form = new URLSearchParams({
    client_id: clientId,
    client_secret: clientSecret,
    grant_type: "authorization_code",
    code,
    redirect_uri: redirectUri,
    code_verifier: codeVerifier,
  });

  const tokenResp = await runtime.fetch("https://discord.com/api/v10/oauth2/token", {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: form.toString(),
  });
  if (!tokenResp.ok) {
    throw new BridgeError(502, "discord_oauth_exchange_failed", "Discord token exchange failed");
  }
  const tokenJson: unknown = await tokenResp.json();
  if (!isRecord(tokenJson)) {
    throw new BridgeError(502, "discord_oauth_exchange_failed", "Invalid Discord token exchange JSON");
  }

  // Provider-verified scope: guild_id MUST come solely from Discord's token exchange response.
  const guildObj = isRecord(tokenJson["guild"]) ? tokenJson["guild"] : null;
  const guildId = guildObj !== null ? readStringField(guildObj, "id")?.trim() ?? "" : "";
  const guildName = guildObj !== null ? readStringField(guildObj, "name")?.trim() ?? "" : "";
  if (guildId.length === 0) {
    throw new BridgeError(502, "discord_oauth_exchange_failed", "Discord token response missing guild.id");
  }

  // Claim guild binding BEFORE any best-effort side effects (409 conflict must not mutate commands or DM bindings).
  const binding = await claimChannelBinding(
    env.DB,
    "discord",
    guildId,
    state.accountId,
    state.hostNodeId,
    state.connectionId,
    nowSec,
  );

  // Installer and shared bot use different credentials. Never infer the bot from the installer.
  const oauthAccessToken = readStringField(tokenJson, "access_token")?.trim() ?? "";
  const [meOutcome, cmdOutcome, botOutcome] = await Promise.allSettled([
    fetchDiscordAuthedUser(oauthAccessToken, runtime),
    registerDiscordGuildCommands(env, runtime, guildId),
    fetchDiscordBotHandle(env, runtime, clientId),
  ]);

  const authedUser = meOutcome.status === "fulfilled" ? meOutcome.value : null;
  const commandsRegistered = cmdOutcome.status === "fulfilled" && cmdOutcome.value.ok;

  if (authedUser !== null) {
    // Best-effort DM routing binding (`user:<id>`): never fail guild OAuth if owned by another account.
    try {
      await claimChannelBinding(
        env.DB,
        "discord",
        `user:${authedUser.userId}`,
        state.accountId,
        state.hostNodeId,
        state.connectionId,
        nowSec,
      );
    } catch {
      // Ignore cross-account user binding conflict; guild binding already succeeded.
    }
  }

  // Managed Discord Bot Token and user access_token NEVER leave the bridge; hand back non-secret metadata only.
  const handoffCode = randomBase64Url(24);
  const handoffExp = nowSec + OAUTH_HANDOFF_TTL_SECS;
  const handoffPayload = {
    platform: "discord",
    connectionId: state.connectionId,
    guildId,
    guildName,
    bindingVersion: binding.version,
    commandsRegistered,
    ...(botOutcome.status === "fulfilled" && botOutcome.value ? { botHandle: botOutcome.value } : {}),
    ...(authedUser !== null ? { authedUserId: authedUser.userId } : {}),
    ...(authedUser?.username !== undefined ? { authedUsername: authedUser.username } : {}),
  };

  await insertUnlessAccountDeleted(
    env.DB.prepare(
      "INSERT INTO pending_oauth " +
        "(handoff_code, kind, platform, account_id, host_node_id, connection_id, host_state_hash, external_scope_id, payload_json, expires_at, created_at) " +
        `SELECT ?, 'handoff', 'discord', ?, ?, ?, ?, ?, ?, ?, ? WHERE ${ACCOUNT_NOT_DELETED_SQL}`,
    )
      .bind(
        handoffCode,
        state.accountId,
        state.hostNodeId,
        state.connectionId,
        state.hostStateHash,
        guildId,
        JSON.stringify(handoffPayload),
        handoffExp,
        nowSec,
        state.accountId,
      ),
  );

  return buildCallbackResponse(target, "discord", handoffCode, state.jti);
}

interface PendingHandoffRow {
  readonly handoff_code: string;
  readonly platform: string;
  readonly account_id: string;
  readonly host_node_id: string;
  readonly host_state_hash: string;
  readonly payload_json: string;
  readonly expires_at: number;
}

interface TelegramBoundHandoffRow {
  readonly handoff_code: string;
  readonly nonce: string;
  readonly account_id: string;
  readonly host_node_id: string;
  readonly connection_id: string;
  readonly bot_id: string;
  readonly chat_id: string;
  readonly telegram_user_id: string;
  readonly chat_title: string;
  readonly bot_username: string;
  readonly binding_version: number;
  readonly bound_at: number;
  readonly expires_at: number;
}

async function redeemTelegramBoundHandoff(
  rawBody: Record<string, unknown>,
  identity: VerifiedHostIdentity,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  rejectClientSuppliedScope(rawBody);
  const handoffCode = readStringField(rawBody, "handoffCode")?.trim() ?? "";
  if (handoffCode.length < 8) {
    throw new BridgeError(400, "invalid_redeem_request", "Missing or invalid handoffCode");
  }
  const suppliedNonce = readStringField(rawBody, "nonce")?.trim() ?? "";
  const suppliedHostState = readStringField(rawBody, "hostState")?.trim() ?? "";

  const nowSec = runtime.nowSec();
  const row = await env.DB.prepare(
    "SELECT handoff_code, nonce, account_id, host_node_id, connection_id, bot_id, chat_id, telegram_user_id, chat_title, bot_username, binding_version, bound_at, expires_at " +
      "FROM telegram_bound_handoffs WHERE handoff_code = ?",
  )
    .bind(handoffCode)
    .first<TelegramBoundHandoffRow>();

  if (row === null) {
    const spent = await env.DB.prepare("SELECT nonce FROM spent_nonces WHERE nonce = ?")
      .bind(`tg-handoff:${handoffCode}`)
      .first<{ readonly nonce: string }>();
    if (spent !== null) {
      throw new BridgeError(
        409,
        "handoff_replayed",
        "Telegram deep-link handoff code has already been redeemed",
      );
    }
    throw new BridgeError(
      404,
      "handoff_not_found",
      "Telegram deep-link handoff code not found or expired",
    );
  }

  if (row.expires_at <= nowSec) {
    await env.DB.prepare("DELETE FROM telegram_bound_handoffs WHERE handoff_code = ?")
      .bind(handoffCode)
      .run();
    throw new BridgeError(410, "handoff_expired", "Telegram deep-link handoff code has expired");
  }

  if (row.account_id !== identity.accountId || row.host_node_id !== identity.nodeId) {
    throw new BridgeError(403, "handoff_owner_mismatch", "Handoff does not belong to this host");
  }

  if (suppliedNonce.length > 0 && !constantTimeEqualText(suppliedNonce, row.nonce)) {
    throw new BridgeError(
      403,
      "state_mismatch",
      "nonce does not match Telegram deep-link handoff",
    );
  }
  if (suppliedHostState.length > 0 && !constantTimeEqualText(suppliedHostState, row.nonce)) {
    throw new BridgeError(
      403,
      "state_mismatch",
      "hostState does not match Telegram deep-link handoff",
    );
  }

  // Idempotent host-bound read before explicit /v1/channels/oauth/ack so a dropped HTTP response,
  // process crash, or local DB fault between redeem and commit never strands the handoff.
  const alreadySpent = await env.DB.prepare("SELECT nonce FROM spent_nonces WHERE nonce = ?")
    .bind(`tg-handoff:${handoffCode}`)
    .first<{ readonly nonce: string }>();
  if (alreadySpent !== null) {
    throw new BridgeError(
      409,
      "handoff_replayed",
      "Telegram deep-link handoff code has already been redeemed",
    );
  }

  return jsonResponse({
    ok: true,
    handoff: {
      platform: "telegram",
      connectionId: row.connection_id,
      botId: row.bot_id,
      chatId: row.chat_id,
      telegramUserId: row.telegram_user_id,
      chatTitle: row.chat_title,
      botUsername: row.bot_username,
      bindingVersion: row.binding_version,
      boundAt: row.bound_at,
    },
  });
}

async function ackTelegramBoundHandoff(
  rawBody: Record<string, unknown>,
  identity: { readonly accountId: string; readonly nodeId: string },
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const handoffCode = readStringField(rawBody, "handoffCode")?.trim() ?? "";
  const suppliedHostState = readStringField(rawBody, "hostState")?.trim() ?? "";
  const suppliedNonce = readStringField(rawBody, "nonce")?.trim() ?? "";
  const proofState = suppliedNonce.length > 0 ? suppliedNonce : suppliedHostState;
  if (handoffCode.length < 8 || proofState.length < 8) {
    throw new BridgeError(400, "invalid_ack_request", "Missing handoffCode or nonce/hostState");
  }
  const nowSec = runtime.nowSec();
  const row = await env.DB.prepare(
    "SELECT handoff_code, nonce, account_id, host_node_id, connection_id, bot_id, chat_id, telegram_user_id, chat_title, bot_username, binding_version, bound_at, expires_at " +
      "FROM telegram_bound_handoffs WHERE handoff_code = ?",
  )
    .bind(handoffCode)
    .first<TelegramBoundHandoffRow>();
  if (row === null) {
    return jsonResponse({ ok: true, acked: true });
  }
  if (row.account_id !== identity.accountId || row.host_node_id !== identity.nodeId) {
    throw new BridgeError(403, "handoff_owner_mismatch", "Handoff does not belong to this host");
  }
  if (!constantTimeEqualText(proofState, row.nonce)) {
    throw new BridgeError(403, "state_mismatch", "nonce/hostState does not match Telegram deep-link handoff");
  }
  await env.DB.batch([
    env.DB.prepare(
      "INSERT INTO spent_nonces (nonce, purpose, expires_at, spent_at) VALUES (?, ?, ?, ?) ON CONFLICT(nonce) DO NOTHING",
    ).bind(`tg-handoff:${handoffCode}`, "telegram_handoff", row.expires_at + 3600, nowSec),
    env.DB.prepare(
      "DELETE FROM telegram_bound_handoffs WHERE handoff_code = ? AND account_id = ? AND host_node_id = ?",
    ).bind(handoffCode, identity.accountId, identity.nodeId),
  ]);
  return jsonResponse({ ok: true, acked: true });
}

export async function handleOAuthRedeem(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const identity = await authenticateHostRequest(request, env, runtime);
  const rawBody = await parseJsonBody<unknown>(request, MAX_CONTROL_BODY_BYTES);
  if (!isRecord(rawBody)) {
    throw new BridgeError(400, "invalid_request", "Expected JSON object body");
  }
  const requestedPlatform = readStringField(rawBody, "platform")?.trim().toLowerCase() ?? "";
  if (requestedPlatform === "telegram") {
    return redeemTelegramBoundHandoff(rawBody, identity, env, runtime);
  }
  if (
    requestedPlatform.length > 0 &&
    requestedPlatform !== "slack" &&
    requestedPlatform !== "discord"
  ) {
    throw new BridgeError(400, "invalid_platform", "Unsupported OAuth platform");
  }

  const handoffCode = readStringField(rawBody, "handoffCode")?.trim() ?? "";
  const hostState = readStringField(rawBody, "hostState")?.trim() ?? "";
  if (handoffCode.length < 8 || hostState.length < 16) {
    throw new BridgeError(400, "invalid_redeem_request", "Missing handoffCode or hostState");
  }

  const nowSec = runtime.nowSec();
  const row = await env.DB.prepare(
    "SELECT handoff_code, platform, account_id, host_node_id, host_state_hash, payload_json, expires_at " +
      "FROM pending_oauth WHERE handoff_code = ? AND kind = 'handoff'",
  )
    .bind(handoffCode)
    .first<PendingHandoffRow>();

  if (row === null) {
    const spent = await env.DB.prepare(
      "SELECT nonce FROM spent_nonces WHERE nonce = ?",
    )
      .bind(`handoff:${handoffCode}`)
      .first<{ readonly nonce: string }>();
    if (spent !== null) {
      throw new BridgeError(409, "handoff_replayed", "OAuth handoff code has already been redeemed");
    }
    throw new BridgeError(404, "handoff_not_found", "OAuth handoff code not found or expired");
  }

  if (row.expires_at <= nowSec) {
    await env.DB.prepare("DELETE FROM pending_oauth WHERE handoff_code = ?")
      .bind(handoffCode)
      .run();
    throw new BridgeError(410, "handoff_expired", "OAuth handoff code has expired");
  }

  if (requestedPlatform.length > 0 && row.platform !== requestedPlatform) {
    throw new BridgeError(403, "platform_mismatch", "Handoff platform does not match request");
  }

  if (row.account_id !== identity.accountId || row.host_node_id !== identity.nodeId) {
    throw new BridgeError(403, "handoff_owner_mismatch", "Handoff does not belong to this host");
  }

  const presentedHash = await sha256Base64Url(hostState);
  if (!constantTimeEqualText(presentedHash, row.host_state_hash)) {
    throw new BridgeError(403, "state_mismatch", "hostState does not match OAuth transaction");
  }

  // Idempotent host-bound read until explicit /v1/channels/oauth/ack commits and purges the row.
  const alreadySpent = await env.DB.prepare("SELECT nonce FROM spent_nonces WHERE nonce = ?")
    .bind(`handoff:${handoffCode}`)
    .first<{ readonly nonce: string }>();
  if (alreadySpent !== null) {
    throw new BridgeError(409, "handoff_replayed", "OAuth handoff code has already been redeemed");
  }

  const payload: unknown = JSON.parse(row.payload_json);
  return jsonResponse({ ok: true, handoff: payload });
}

export async function handleOAuthAck(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const identity = await authenticateHostRequest(request, env, runtime);
  const rawBody = await parseJsonBody<unknown>(request, MAX_CONTROL_BODY_BYTES);
  if (!isRecord(rawBody)) {
    throw new BridgeError(400, "invalid_request", "Expected JSON object body");
  }
  const requestedPlatform = readStringField(rawBody, "platform")?.trim().toLowerCase() ?? "";
  if (requestedPlatform === "telegram") {
    return ackTelegramBoundHandoff(rawBody, identity, env, runtime);
  }
  const handoffCode = readStringField(rawBody, "handoffCode")?.trim() ?? "";
  const hostState = readStringField(rawBody, "hostState")?.trim() ?? "";
  if (handoffCode.length < 8 || hostState.length < 16) {
    throw new BridgeError(400, "invalid_ack_request", "Missing handoffCode or hostState");
  }
  const nowSec = runtime.nowSec();
  const row = await env.DB.prepare(
    "SELECT handoff_code, platform, account_id, host_node_id, host_state_hash, payload_json, expires_at " +
      "FROM pending_oauth WHERE handoff_code = ? AND kind = 'handoff'",
  )
    .bind(handoffCode)
    .first<PendingHandoffRow>();
  if (row === null) {
    return jsonResponse({ ok: true, acked: true });
  }
  if (requestedPlatform.length > 0 && row.platform !== requestedPlatform) {
    throw new BridgeError(403, "platform_mismatch", "Handoff platform does not match request");
  }
  if (row.account_id !== identity.accountId || row.host_node_id !== identity.nodeId) {
    throw new BridgeError(403, "handoff_owner_mismatch", "Handoff does not belong to this host");
  }
  const presentedHash = await sha256Base64Url(hostState);
  if (!constantTimeEqualText(presentedHash, row.host_state_hash)) {
    throw new BridgeError(403, "state_mismatch", "hostState does not match OAuth transaction");
  }
  // Atomically mark spent and purge the handoff row so 0 workspace tokens remain at rest in D1.
  await env.DB.batch([
    env.DB.prepare(
      "INSERT INTO spent_nonces (nonce, purpose, expires_at, spent_at) VALUES (?, ?, ?, ?) ON CONFLICT(nonce) DO NOTHING",
    ).bind(`handoff:${handoffCode}`, "oauth_handoff", row.expires_at + 3600, nowSec),
    env.DB.prepare(
      "DELETE FROM pending_oauth WHERE handoff_code = ? AND kind = 'handoff' AND account_id = ? AND host_node_id = ?",
    ).bind(handoffCode, identity.accountId, identity.nodeId),
  ]);
  return jsonResponse({ ok: true, acked: true });
}

export async function handleTelegramDeepLinkStart(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const url = new URL(request.url);
  const dup = findDuplicateQueryParam(url);
  if (dup !== null) {
    throw new BridgeError(400, "duplicate_query_param", `Duplicate query parameter '${dup}'`);
  }

  const identity = await authenticateHostRequest(request, env, runtime);
  const stateSecret = requireStateSecret(env);
  const botUsername = env.TELEGRAM_BOT_USERNAME?.trim() ?? "";
  if (botUsername.length === 0) {
    throw new BridgeError(503, "telegram_unconfigured", "TELEGRAM_BOT_USERNAME is not configured");
  }

  const rawBody = await parseJsonBody<unknown>(request, MAX_CONTROL_BODY_BYTES);
  if (!isRecord(rawBody)) {
    throw new BridgeError(400, "invalid_request", "Expected JSON object body");
  }
  rejectClientSuppliedScope(rawBody);
  const connectionId = readStringField(rawBody, "connectionId")?.trim() ?? "";
  const botId = readStringField(rawBody, "botId")?.trim() || "main";
  if (!validAccountId(connectionId)) {
    throw new BridgeError(400, "invalid_connection_id", "Missing or invalid connectionId");
  }
  if (!validAccountId(botId)) {
    throw new BridgeError(400, "invalid_bot_id", "Invalid botId");
  }

  const randPart = new Uint8Array(16);
  crypto.getRandomValues(randPart);
  const mac = await hmacSha256(stateSecret, `tg-deeplink:${hexEncode(randPart)}`);
  const combined = new Uint8Array(32);
  combined.set(randPart, 0);
  combined.set(mac.slice(0, 16), 16);
  const nonce = base64UrlEncode(combined);

  const nowSec = runtime.nowSec();
  const expiresAt = nowSec + DEEPLINK_TTL_SECS;

  await insertUnlessAccountDeleted(
    env.DB.prepare(
      "INSERT INTO pending_deeplinks (nonce, platform, account_id, host_node_id, connection_id, bot_id, expires_at, created_at) " +
        `SELECT ?, 'telegram', ?, ?, ?, ?, ?, ? WHERE ${ACCOUNT_NOT_DELETED_SQL}`,
    )
      .bind(nonce, identity.accountId, identity.nodeId, connectionId, botId, expiresAt, nowSec, identity.accountId),
  );

  return jsonResponse({
    deepLinkUrl: `https://t.me/${encodeURIComponent(botUsername)}?start=${nonce}`,
    nonce,
    expiresAt,
  });
}

export async function handleBindingUnbind(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
): Promise<Response> {
  const identity = await authenticateHostRequest(request, env, runtime);
  const rawBody = await parseJsonBody<unknown>(request, MAX_CONTROL_BODY_BYTES);
  if (!isRecord(rawBody)) {
    throw new BridgeError(400, "invalid_request", "Expected JSON object body");
  }
  const platform = readStringField(rawBody, "platform")?.trim() ?? "";
  const externalScopeId = readStringField(rawBody, "externalScopeId")?.trim() ?? "";
  if (platform !== "slack" && platform !== "discord" && platform !== "telegram") {
    throw new BridgeError(400, "invalid_platform", "platform must be slack, discord, or telegram");
  }
  if (externalScopeId.length === 0) {
    throw new BridgeError(400, "invalid_scope", "externalScopeId is required");
  }

  const nowSec = runtime.nowSec();
  const existing = await env.DB.prepare(
    "SELECT platform, external_scope_id, account_id, host_node_id, connection_id, status, version, bound_at, updated_at " +
      "FROM channel_bindings WHERE platform = ? AND external_scope_id = ? AND status = 'active'",
  )
    .bind(platform, externalScopeId)
    .first<ChannelBindingRow>();

  if (
    existing === null ||
    existing.account_id !== identity.accountId ||
    existing.host_node_id !== identity.nodeId
  ) {
    throw new BridgeError(
      404,
      "binding_not_found",
      "No active binding owned by this host for the requested scope",
    );
  }

  const revokeScopeStmt = env.DB.prepare(
    "UPDATE channel_bindings SET status = 'revoked', version = version + 1, updated_at = ? " +
      "WHERE platform = ? AND external_scope_id = ? AND account_id = ? AND host_node_id = ? AND status = 'active'",
  ).bind(nowSec, platform, externalScopeId, identity.accountId, identity.nodeId);

  let changes = 0;
  if (platform === "discord" && !externalScopeId.startsWith("user:")) {
    // Atomically revoke the guild binding and, if no other active guild binding remains
    // for this connection, cascade-revoke its DM user:<id> routing in one D1 batch transaction.
    const cascadeDmStmt = env.DB.prepare(
      "UPDATE channel_bindings SET status = 'revoked', version = version + 1, updated_at = ? " +
        "WHERE platform = 'discord' AND account_id = ? AND host_node_id = ? AND connection_id = ? " +
        "AND external_scope_id LIKE 'user:%' AND status = 'active' " +
        "AND NOT EXISTS (" +
        "SELECT 1 FROM channel_bindings " +
        "WHERE platform = 'discord' AND account_id = ? AND host_node_id = ? AND connection_id = ? " +
        "AND external_scope_id NOT LIKE 'user:%' AND status = 'active'" +
        ")",
    ).bind(
      nowSec,
      identity.accountId,
      identity.nodeId,
      existing.connection_id,
      identity.accountId,
      identity.nodeId,
      existing.connection_id,
    );
    const batchRes = await env.DB.batch([revokeScopeStmt, cascadeDmStmt]);
    changes = batchRes[0]?.meta.changes ?? 0;
  } else {
    const res = await revokeScopeStmt.run();
    changes = res.meta.changes ?? 0;
  }

  if (changes === 0) {
    throw new BridgeError(
      404,
      "binding_not_found",
      "No active binding owned by this host for the requested scope",
    );
  }

  return jsonResponse({
    ok: true,
    platform,
    externalScopeId,
    status: "revoked",
  });
}

const DISCORD_USER_ID_RE = /^[A-Za-z0-9_-]{1,64}$/;
const DISCORD_ME_TIMEOUT_MS = 4_000;

async function fetchDiscordBotHandle(env: Env, runtime: AuthRuntime, clientId: string): Promise<string | null> {
  const token = env.DISCORD_BOT_TOKEN?.trim();
  if (!token) return null;
  const response = await runtime.fetch("https://discord.com/api/v10/users/@me", {
    method: "GET",
    headers: { authorization: `Bot ${token}`, accept: "application/json" },
    redirect: "manual",
    signal: AbortSignal.timeout(DISCORD_ME_TIMEOUT_MS),
  });
  if (!response.ok) return null;
  const bot: unknown = await response.json();
  if (!isRecord(bot) || bot.bot !== true || bot.id !== clientId) return null;
  const handle = readStringField(bot, "username")?.trim();
  return handle && handle.length <= 32 && !handle.includes(token) ? handle : null;
}

async function fetchDiscordAuthedUser(
  accessToken: string,
  runtime: AuthRuntime,
): Promise<{ readonly userId: string; readonly username?: string } | null> {
  if (accessToken.length === 0) {
    return null;
  }
  try {
    const signal =
      typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function"
        ? AbortSignal.timeout(DISCORD_ME_TIMEOUT_MS)
        : undefined;
    const resp = await runtime.fetch("https://discord.com/api/v10/users/@me", {
      method: "GET",
      headers: {
        authorization: `Bearer ${accessToken}`,
        accept: "application/json",
      },
      ...(signal !== undefined ? { signal } : {}),
    });
    if (!resp.ok) {
      return null;
    }
    const me: unknown = await resp.json();
    if (!isRecord(me)) {
      return null;
    }
    const userId = readStringField(me, "id")?.trim() ?? "";
    if (!DISCORD_USER_ID_RE.test(userId)) {
      return null;
    }
    const globalName = readStringField(me, "global_name")?.trim() ?? "";
    const rawUsername = readStringField(me, "username")?.trim() ?? "";
    const username = globalName.length > 0 ? globalName : rawUsername.length > 0 ? rawUsername : undefined;
    return { userId, ...(username !== undefined ? { username } : {}) };
  } catch {
    return null;
  }
}
