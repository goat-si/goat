import { requireNativeModule, requireOptionalNativeModule } from "expo";
import { MAX_ACTIVE_SOCKETS, isMachineSocketCapEnforced } from "./socketCap";

export type SocketPurpose = "machine" | "pairing";

export const ERR_PEN_REFUSED = "ERR_PEN_REFUSED";
export const ERR_PEN_OVER_CAP = "ERR_PEN_OVER_CAP";
export const ERR_PEN_OPEN = "ERR_PEN_OPEN";

export const PEN_CLOSE_CODE_NOT_ADMITTED = 4401;
export const PEN_CLOSE_CODE_OFFLINE = 4404;
export const PEN_CLOSE_CODE_OVER_CAP = 4430;

export type AccountRoomNetworkState = "wifi" | "cellular" | "offline" | "background" | "foreground";
export type PushPlatform = "ios" | "android";
export type PushEnvironment = "production" | "sandbox";

export interface NodeOptions {
  noiseKey: string;
  requestId: string;
  nodeId: string;
  noisePub: string;
  relays: string[];
  /**
   * The machine's direct addresses from its pairing QR (CONTRACT v1.7 "Pairing QR"), canonical ip:port, raced beside
   * LAN discovery's and the relays; Go drops any it cannot dial. A machine paired from a relay-less QR has only these.
   */
  direct?: string[];
  service: string;
  timeoutMs: number;
}
export interface PairOptions extends NodeOptions { inviteSecret: string }
export interface MobileDeviceLoginStartOptions {
  noiseKey: string;
  loginUrl?: string;
  provider: "google" | "github";
  deviceName: string;
  timeoutMs?: number;
}
export interface MobileDeviceLoginStartResult {
  provider: "google" | "github";
  deviceCode: string;
  userCode: string;
  verificationUri: string;
  expiresInSec: number;
  intervalSec: number;
}
export interface MobileDeviceTokenPollOptions {
  noiseKey: string;
  loginUrl?: string;
  deviceCode: string;
  timeoutMs?: number;
}
export interface MobileOfferedMember {
  nodeId: string;
  name: string;
  noisePub: string;
  relays: string[];
}
export interface MobileDeviceTokenPollResult {
  pending: boolean;
  slowDown?: boolean;
  accountId?: string;
  sub?: string;
  email?: string;
  provider?: "google" | "github";
  assertionJson?: string;
  entitlement?: string;
  meshId?: string;
  members?: MobileOfferedMember[];
}
export interface AccountPhoneAdmitOptions extends NodeOptions {
  assertionJson: string;
  deviceName: string;
  platform: PushPlatform | "mobile";
}
export interface AccountPhoneAdmitResult {
  requestId: string;
  code: string;
  machineName: string;
  nodeId: string;
  noisePub: string;
  expiresAt: string;
}
export interface AccountRoomKeyFetchResult {
  status: number;
  accountId?: string;
  meshId?: string;
  roomKey?: string;
  relayUrl?: string;
}
/**
 * racer: a machine socket opened beside one it may replace (the foreground resume race). With the machine socket cap
 * enforced it may take one slot past MAX_ACTIVE_SOCKETS, never more; the slot frees when either socket closes.
 */
export interface SocketOptions extends NodeOptions { path: string; purpose?: SocketPurpose; racer?: boolean }
export type HttpFetchMethod = "GET" | "HEAD";
export type HttpUploadMethod = "POST" | "PUT" | "PATCH";
/**
 * The owner tag of a request made with a retirable phone key (the signed-in account's): the key's reference (never key
 * material) and the generation penOwnerGeneration gave before the key was read. Both or neither. Native refuses a
 * generation the owner has moved past (commitPenOwnerRetirement), and sweepPenOwner stops what it still runs.
 */
export interface PenOwnerTag {
  owner?: string;
  ownerGen?: number;
}
export interface FetchToSinkOptions extends NodeOptions, PenOwnerTag {
  method?: HttpFetchMethod;
  path: string;
  headers?: Record<string, string>;
  sinkPath: string;
  maxBytes?: number;
  keepPartial?: boolean;
  appendOn206?: boolean;
}
export interface FetchToSinkResult {
  status: number;
  headers: Record<string, string>;
  contentType: string;
  bytesWritten: number;
}
export interface UploadOptions extends NodeOptions, PenOwnerTag {
  method?: HttpUploadMethod;
  path: string;
  headers?: Record<string, string>;
  sourcePath?: string;
  bodyBase64?: string;
  bodyText?: string;
}
export interface UploadResult {
  status: number;
  headers: Record<string, string>;
  contentType: string;
  body: string;
}
export interface MediaProxyRouteOptions extends NodeOptions, PenOwnerTag {
  path: string;
}
export interface SocketMessage { socketId: string; text: string }
export interface SocketMessages { socketId: string; texts: ReadonlyArray<string> }
export interface SocketClose { socketId: string; code: number; reason: string; clean: boolean; error?: string }
/**
 * One socket's coalesced heartbeat from the Rust client core (modules/goat-pen-rs, PRD Part 12 P12-9): frames native
 * code kept from JavaScript since the previous one. At most one per second per socket while it streams.
 */
export interface TransportActivity { socketId: string; sequence: number; frames: number; bytes: number }

export interface NodePresence {
  nodeId: string;
  name?: string;
  online: boolean;
  lastSeenMs: number;
  relay?: string;
  metaJson?: string;
}
export interface AccountRoomPresenceSnapshot {
  accountId: string;
  nodes: NodePresence[];
}
export interface AccountRoomPresenceEvent {
  roomId: string;
  snapshotJson: string;
  snapshot?: AccountRoomPresenceSnapshot;
}
export interface AccountRoomStateEvent {
  roomId: string;
  state: string;
}
export interface AccountRoomErrorEvent {
  roomId: string;
  message: string;
}
export interface SubscribeAccountRoomOptions {
  noiseKey: string;
  accountId: string;
  roomKey: string;
  relayUrl: string;
  entitlement?: string;
}

export interface RegisterPushDeviceOptions {
  noiseKey: string;
  baseUrl: string;
  accountId: string;
  deviceId: string;
  platform: PushPlatform;
  pushToken: string;
  environment?: PushEnvironment;
  /** The account's relay entitlement JWT, sent as Authorization: Bearer (entitlement-enforcing Pen relays require it). */
  entitlement?: string;
  timeoutMs?: number;
}
export interface PushRegistrationResult {
  deviceId: string;
  statusCode: number;
  registered: boolean;
  registeredAtMs: number;
}
export interface UnregisterPushDeviceOptions {
  noiseKey: string;
  baseUrl: string;
  accountId: string;
  deviceId: string;
  /** The account's relay entitlement JWT, sent as Authorization: Bearer. */
  entitlement?: string;
  timeoutMs?: number;
}
export interface SilentBadgeSyncInput {
  accountId: string;
  unreadCount: number;
  needsYouCount: number;
  seq: number;
  sentAtMs: number;
}
export interface SilentBadgeSync extends SilentBadgeSyncInput {
  totalCount: number;
  silent: boolean;
}

export interface SleepIngressHandle {
  handleId: string;
  publicKey: string;
  privateKey: string;
}
export interface RestoredSleepIngressHandle {
  handleId: string;
  publicKey: string;
}
export interface SleepDrainResult {
  items: string[];
  rejectedCount: number;
  lastError: string;
}
export interface SleepRelayPulledItem {
  /** Queue handle that leased this item; pass it to the v2 ACK. */
  handleId: string;
  id: string;
  payload: string;
  senderPub: string;
  /** Stable idempotency key. Atomically persist this digest with the applied payload before ACK. */
  envelopeDigest: string;
}
export type SleepRelayItem = SleepRelayPulledItem;
export interface SleepRelayPullResult {
  items: SleepRelayPulledItem[];
  /**
   * Envelope IDs rejected during decrypt/auth/replay validation.
   * Do not acknowledge rejected IDs blindly.
   */
  rejectedIds: string[];
  rejectedCount: number;
  lastError: string;
  nextCursor: string;
  hasMore: boolean;
  ackedCount: number;
  ackError: string;
}
export interface SleepPostResult {
  envelopeId: string;
  statusCode: number;
  queuedAtMs: number;
}
export interface PullSleepIngressOptions {
  handleId: string;
  noiseKey: string;
  baseUrl: string;
  accountId: string;
  deviceId: string;
  cursor?: string;
  limit?: number;
  /** At-most-once: ACK happens before this result reaches the consumer. Prefer manual ACK. */
  autoAck?: boolean;
  timeoutMs?: number;
}
export interface AckSleepIngressOptions {
  /** With a handle, ackIds are envelope digests and ACK is bound to this queue (v2). */
  handleId?: string;
  noiseKey: string;
  baseUrl: string;
  accountId: string;
  deviceId: string;
  ackIds: string[];
  timeoutMs?: number;
}
export interface PostSealedSleepEnvelopeOptions {
  noiseKey: string;
  baseUrl: string;
  accountId: string;
  deviceId: string;
  envelope: string;
  timeoutMs?: number;
}

type Subscription = { remove(): void };
interface NativeSocketOptions extends NodeOptions { path: string }
/** The phone's network path as the native monitor sees it (iOS NWPathMonitor, Android network callbacks, VPN included). */
export interface NetworkPathEvent { summary: string; satisfied: boolean }
/** A socket's winning path: a direct session, one a relay carries, or "" while unknown. */
export type SocketPathKind = "direct" | "relay" | "";
/** A direct address LAN discovery resolved for a node (debounced natively). */
export interface LanCandidateEvent { nodeId: string }
export interface BackgroundQuiesceEvent { elapsedMs: number }
/**
 * What LAN discovery (mDNS _pen._tcp) knows of one node, for the Direct connection diagnosis.
 * permission: "denied" when iOS Local Network access is off for GOAT (the browse waits with PolicyDenied), "granted"
 * once a browse ran (Android needs no permission), "unknown" before. lastResult: how the node's latest resolution ended ("" none yet).
 */
export interface LanDiscoveryStatus {
  permission: "unknown" | "granted" | "denied";
  browsing: boolean;
  advertised: boolean;
  resolved: boolean;
  lastResult: "" | "resolved" | "timeout" | "unusable" | "denied";
}
interface NativeAccountRoomPresenceEvent { roomId: string; snapshotJson: string }

interface NativePen {
  peekAllowedRelays?(): string[] | null;
  allowedRelays(): Promise<string[]>;
  forgetDirectAddrs(nodeId: string): Promise<void>;
  clearDirectAddrs(): Promise<void>;
  // The fenced sign-out forget; absent on native builds older than this JS.
  forgetDirectAddrsStoredBefore?(nodeId: string, atMs: number): Promise<void>;
  newIdentity(): Promise<{noiseKey: string; noisePub: string}>;
  noisePubFromKey(noiseKey: string): Promise<string>;
  signPubFromKey(noiseKey: string): Promise<string>;
  cancelOpen(requestId: string): Promise<void>;
  pair(options: PairOptions): Promise<{pairingId: string; code: string; sas: string; handshakeHash: string}>;
  startMobileDeviceLogin?(options: MobileDeviceLoginStartOptions): Promise<string>;
  pollMobileDeviceToken?(options: MobileDeviceTokenPollOptions): Promise<string>;
  requestAccountPhoneAdmit?(options: AccountPhoneAdmitOptions): Promise<string>;
  fetchAccountRoomKey?(options: NodeOptions): Promise<string>;
  pairRequest(id: string, method: string, path: string, body: string, timeoutMs: number): Promise<{status: number; body: string}>;
  closePairing(id: string): Promise<void>;
  openSocket(options: NativeSocketOptions): Promise<string>;
  sendText(id: string, text: string): Promise<void>;
  sendSpeech(id: string, pcm: string): Promise<void>;
  closeSocket(id: string, code: number, reason: string): Promise<void>;
  fetchToSink(options: FetchToSinkOptions): Promise<FetchToSinkResult>;
  upload(options: UploadOptions): Promise<UploadResult>;
  registerMediaProxyRoute?(options: MediaProxyRouteOptions): Promise<string>;
  unregisterMediaProxyRoute?(routeUrl: string): Promise<void>;
  evictPenTunnelSessions?(): Promise<number>;
  closeIdleTunnelSessionsForNode?(noiseKey: string, nodeId: string): Promise<void>;
  // Owner generations; absent on native builds older than this JS (penOwnerApisAvailable).
  penOwnerGeneration?(owner: string): Promise<number>;
  commitPenOwnerRetirement?(owner: string): Promise<number>;
  sweepPenOwner?(owner: string, belowGen: number): Promise<number>;
  subscribeAccountRoom(options: SubscribeAccountRoomOptions): Promise<string>;
  publishAccountRoomPresence(roomId: string, nodeId: string, name: string, online: boolean, relay: string): Promise<void>;
  updateAccountRoomNetworkState(roomId: string, state: AccountRoomNetworkState): Promise<void>;
  accountRoomSnapshot(roomId: string): Promise<string>;
  stopAccountRoom(roomId: string): Promise<void>;
  registerPushDevice(options: Required<Pick<RegisterPushDeviceOptions, "noiseKey" | "baseUrl" | "accountId" | "deviceId" | "platform" | "pushToken" | "entitlement" | "timeoutMs">> & { environment: string }): Promise<PushRegistrationResult>;
  unregisterPushDevice(options: Required<UnregisterPushDeviceOptions>): Promise<void>;
  encodeSilentBadgeSync(options: SilentBadgeSyncInput): Promise<string>;
  decodeSilentBadgeSync(rawJson: string): Promise<SilentBadgeSync>;
  createSleepIngress(maxDepth: number, maxPayload: number): Promise<SleepIngressHandle>;
  restoreSleepIngress(privateKey: string, maxDepth: number, maxPayload: number): Promise<RestoredSleepIngressHandle>;
  addSleepIngressTrustedSender(handleId: string, ed25519Pub: string): Promise<void>;
  setSleepIngressRequireAuth(handleId: string, require: boolean): Promise<void>;
  enqueueSleepIngressEnvelope(handleId: string, envelope: string): Promise<void>;
  openSleepIngressEnvelope(handleId: string, envelope: string): Promise<string>;
  drainSleepIngress(handleId: string): Promise<string>;
  pullSleepIngressFromRelay(options: { handleId: string; noiseKey: string; baseUrl: string; accountId: string; deviceId: string; cursor: string; limit: number; autoAck: boolean; timeoutMs: number }): Promise<string>;
  ackSleepIngressRelay(options: { noiseKey: string; baseUrl: string; accountId: string; deviceId: string; ackIdsCsv: string; timeoutMs: number }): Promise<void>;
  ackSleepIngressRelayV2?(options: { handleId: string; noiseKey: string; baseUrl: string; accountId: string; deviceId: string; ackIdsCsv: string; timeoutMs: number }): Promise<void>;
  sleepIngressAckVersion?(): Promise<number>;
  exportSleepIngressState?(handleId: string): Promise<string>;
  setSleepIngressLeaseDuration?(handleId: string, durationMs: number): Promise<void>;
  releaseSleepIngressLease?(handleId: string, digest: string): Promise<void>;
  postSealedSleepEnvelope(options: { noiseKey: string; baseUrl: string; accountId: string; deviceId: string; envelope: string; timeoutMs: number }): Promise<string>;
  sealSleepEnvelope(recipientPub: string, plaintext: string): Promise<string>;
  sealSleepEnvelopeSigned(recipientPub: string, noiseKey: string, plaintext: string): Promise<string>;
  stopSleepIngress(handleId: string): Promise<void>;
  addListener(event: "onSocketMessage", listener: (value: SocketMessage) => void): Subscription;
  addListener(event: "onSocketMessages", listener: (value: SocketMessages) => void): Subscription;
  addListener(event: "onSocketClose", listener: (value: SocketClose) => void): Subscription;
  addListener(event: "onAccountRoomPresence", listener: (value: NativeAccountRoomPresenceEvent) => void): Subscription;
  addListener(event: "onAccountRoomState", listener: (value: AccountRoomStateEvent) => void): Subscription;
  addListener(event: "onAccountRoomError", listener: (value: AccountRoomErrorEvent) => void): Subscription;
  addListener(event: "onNetworkPathChanged", listener: (value: NetworkPathEvent) => void): Subscription;
  addListener(event: "onLanCandidateResolved", listener: (value: LanCandidateEvent) => void): Subscription;
  addListener(event: "onBackgroundQuiesce", listener: (value: BackgroundQuiesceEvent) => void): Subscription;
  // Part 8 TS-4; absent on a native build older than this JS (the callers treat that as unknown).
  socketPath?(id: string): Promise<string>;
  localTailnet?(): Promise<boolean>;
  forgetRelayWinners?(): Promise<void>;
  forgetNodeRelayWinner?(nodeId: string): Promise<void>;
  networkPathSummary?(): Promise<string | null>;
  // LAN discovery diagnostics; absent on native builds older than this JS.
  lanCandidates?(nodeId: string): string;
  lanDiscoveryStatus?(nodeId: string): Promise<Partial<LanDiscoveryStatus>>;
  getApprovalSigningKeyStatus?(): Promise<ApprovalSigningKeyStatus>;
  provisionApprovalSigningKey?(reason: string): Promise<ProvisionApprovalSigningKeyResult>;
  signApprovalTranscript?(transcriptBase64Url: string, reason: string): Promise<SignApprovalTranscriptResult>;
  resetApprovalSigningKey?(): Promise<void>;
}

export type ApprovalBiometricProtection =
  | "ios_keychain_biometry"
  | "android_keystore_biometric_aes"
  | "simulator_memory"
  | "unavailable";

export interface ApprovalSigningKeyStatus {
  provisioned: boolean;
  signPub?: string;
  biometricAvailable: boolean;
  biometricProtection: ApprovalBiometricProtection;
}

export interface ProvisionApprovalSigningKeyResult {
  signPub: string;
  biometricProtection: ApprovalBiometricProtection;
}

export interface SignApprovalTranscriptResult {
  signature: string;
  signPub: string;
  biometricProtection: ApprovalBiometricProtection;
}
const native = requireNativeModule<NativePen>("GoatPen");

const VALID_ACCOUNT_ID = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/;
const VALID_DEVICE_ID = /^[A-Za-z0-9_.-]{1,128}$/;
const VALID_ENVELOPE_ID = /^[A-Za-z0-9_.:-]{1,128}$/;
const VALID_B64URL = /^[A-Za-z0-9_-]+$/;
const VALID_NETWORK_STATES = new Set<AccountRoomNetworkState>(["wifi", "cellular", "offline", "background", "foreground"]);

function checkKey(value: string, bytes: number): void {
  if (typeof value !== "string" || !VALID_B64URL.test(value) || value.length !== Math.ceil(bytes * 8 / 6)) throw new TypeError("invalid base64url key");
  // The unused bits of the final base64 digit must be zero.
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  const lastChar = value.charAt(value.length - 1);
  const remainder = bytes % 3;
  if ((remainder === 1 && (alphabet.indexOf(lastChar) & 15) !== 0) || (remainder === 2 && (alphabet.indexOf(lastChar) & 3) !== 0)) throw new TypeError("noncanonical base64url key");
}
function checkBase64Url(value: string, label: string, allowEmpty = false): void {
  if (typeof value !== "string") throw new TypeError(`${label} must be a base64url string`);
  if (value.length === 0) {
    if (!allowEmpty) throw new TypeError(`${label} must be non-empty base64url`);
    return;
  }
  if (!VALID_B64URL.test(value) || value.length % 4 === 1) throw new TypeError(`invalid base64url ${label}`);
}
function checkAccountId(accountId: string): void {
  if (typeof accountId !== "string" || !VALID_ACCOUNT_ID.test(accountId) || accountId.includes("..")) throw new TypeError("invalid accountId");
}
function checkDeviceId(deviceId: string): void {
  if (typeof deviceId !== "string" || !VALID_DEVICE_ID.test(deviceId) || deviceId.includes("..")) throw new TypeError("invalid deviceId");
}
function checkTimeout(timeoutMs: number | undefined, fallback = 15000): number {
  const resolved = timeoutMs ?? fallback;
  if (!Number.isInteger(resolved) || resolved < 1 || resolved > 120000) throw new RangeError("timeoutMs must be 1..120000");
  return resolved;
}
function checkHttpBaseUrl(baseUrl: string, label: string): void {
  if (typeof baseUrl !== "string" || baseUrl.trim() === "") throw new TypeError(`${label} is required`);
  let parsed: URL;
  try {
    parsed = new URL(baseUrl.trim());
  } catch {
    throw new TypeError(`invalid ${label}`);
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw new TypeError(`${label} must use https (or http for loopback)`);
  }
  if (parsed.protocol === "http:") {
    const host = parsed.hostname.toLowerCase();
    const isLoopback = host === "localhost" || host === "127.0.0.1" || host === "::1" || host === "[::1]";
    if (!isLoopback) throw new TypeError(`plain http ${label} is only allowed for loopback hosts`);
  }
}
function checkNode(options: NodeOptions): void {
  checkKey(options.noiseKey, 32); checkKey(options.noisePub, 32);
  const line = (value: unknown) => typeof value !== "string" || value.trim() === "" || value.includes("\n");
  if (!Array.isArray(options.relays) || options.relays.some(line)) throw new TypeError("each relay is one non-empty line");
  const direct = options.direct ?? [];
  if (!Array.isArray(direct) || direct.length > 16 || direct.some(line)) throw new TypeError("direct addresses are at most 16 lines");
  if (options.relays.length === 0 && direct.length === 0) throw new TypeError("at least one relay or direct address is required");
  checkTimeout(options.timeoutMs);
  if (!options.nodeId || !options.service) throw new TypeError("nodeId and service are required");
}

/** Throws unless options carry no owner tag, or a whole one this native build can enforce. */
function checkOwnerTag(options: PenOwnerTag): void {
  if (options.owner === undefined && options.ownerGen === undefined) return;
  if (typeof options.owner !== "string" || options.owner === "" || !Number.isSafeInteger(options.ownerGen) || (options.ownerGen ?? 0) < 1) {
    throw new TypeError("owner and ownerGen go together");
  }
  if (!penOwnerApisAvailable()) throw new TypeError("this native build cannot tag a request with its owner");
}

function readErrorProps(error: unknown): { code?: string | number; message?: string } {
  if (typeof error !== "object" || error === null) return {};
  const record = error as { code?: unknown; message?: unknown; error?: unknown };
  const code = typeof record.code === "string" || typeof record.code === "number" ? record.code : undefined;
  const message = typeof record.message === "string" ? record.message : typeof record.error === "string" ? record.error : undefined;
  return { code, message };
}

export function isPenRefusedError(error: unknown): boolean {
  const { code, message } = readErrorProps(error);
  return (
    code === ERR_PEN_REFUSED ||
    code === PEN_CLOSE_CODE_NOT_ADMITTED ||
    (typeof message === "string" &&
      (message.startsWith(`${ERR_PEN_REFUSED}: `) ||
        message.includes("closed:4401") ||
        message.includes("closed 4401")))
  );
}

export function isPenOverCapError(error: unknown): boolean {
  const { code, message } = readErrorProps(error);
  return (
    code === ERR_PEN_OVER_CAP ||
    code === PEN_CLOSE_CODE_OVER_CAP ||
    (typeof message === "string" &&
      (message.startsWith(`${ERR_PEN_OVER_CAP}: `) ||
        message.includes("closed:4430") ||
        message.includes("closed 4430")))
  );
}

export function getPenErrorCloseCode(error: unknown): number | null {
  if (isPenOverCapError(error)) return PEN_CLOSE_CODE_OVER_CAP;
  if (isPenRefusedError(error)) return PEN_CLOSE_CODE_NOT_ADMITTED;
  const { code, message } = readErrorProps(error);
  if (code === PEN_CLOSE_CODE_OFFLINE) return PEN_CLOSE_CODE_OFFLINE;
  if (typeof message === "string") {
    if (message.includes("(4430)") || message.includes("closed:4430") || message.includes("closed 4430")) return PEN_CLOSE_CODE_OVER_CAP;
    if (message.includes("(4401)") || message.includes("closed:4401") || message.includes("closed 4401")) return PEN_CLOSE_CODE_NOT_ADMITTED;
    if (message.includes("(4404)") || message.includes("closed:4404") || message.includes("closed 4404")) return PEN_CLOSE_CODE_OFFLINE;
  }
  return null;
}

export const newIdentity = () => native.newIdentity();
export function noisePubFromKey(noiseKey: string) { checkKey(noiseKey, 32); return native.noisePubFromKey(noiseKey); }
export function signPubFromKey(noiseKey: string) { checkKey(noiseKey, 32); return native.signPubFromKey(noiseKey); }
export { MAX_ACTIVE_SOCKETS, isMachineSocketCapEnforced, setEnforceMachineSocketCap } from "./socketCap";
export const MAX_PAIRING_SOCKETS = 1;
export const MAX_QUEUED_CHARS = 8 * 1024 * 1024;
export const BACKPRESSURE_CHUNK_BYTES = 64 * 1024;

export interface SocketBackpressureState {
  readonly queuedChars: number;
  readonly highWaterChars: number;
  readonly maxQueuedChars: number;
  readonly pressured: boolean;
}

const inFlight = new Set<string>();
const inFlightSocketOpens = new Set<string>();
const activeSockets = new Set<string>();
const inFlightPairingSocketOpens = new Set<string>();
const activePairingSockets = new Set<string>();
const outboundQueuedBytes = new Map<string, number>();
const outboundChains = new Map<string, Promise<void>>();

export function activeSocketCount(): number {
  return activeSockets.size + inFlightSocketOpens.size;
}

export function activePairingSocketCount(): number {
  return activePairingSockets.size + inFlightPairingSocketOpens.size;
}

export function getSocketBackpressure(id: string): SocketBackpressureState {
  const inbound = pendingMessages.get(id)?.bytes ?? 0;
  const outbound = outboundQueuedBytes.get(id) ?? 0;
  const queuedChars = inbound + outbound;
  return {
    queuedChars,
    highWaterChars: BACKPRESSURE_CHUNK_BYTES,
    maxQueuedChars: MAX_QUEUED_CHARS,
    pressured: queuedChars >= BACKPRESSURE_CHUNK_BYTES,
  };
}

function open<T>(requestId: string, start: () => Promise<T>): Promise<T> {
  if (typeof requestId !== "string" || !requestId.trim() || inFlight.has(requestId)) throw new TypeError("requestId must be non-empty and unique while in flight");
  inFlight.add(requestId);
  try { return Promise.resolve(start()).finally(() => { inFlight.delete(requestId); }); }
  catch (error) { inFlight.delete(requestId); throw error; }
}
export function cancelOpen(requestId: string) {
  inFlightSocketOpens.delete(requestId);
  inFlightPairingSocketOpens.delete(requestId);
  return native.cancelOpen(requestId);
}
export function allowedRelays(): Promise<string[]> {
  // Older binaries and early callers still read the same channel list asynchronously.
  try {
    const ready = native.peekAllowedRelays?.();
    if (Array.isArray(ready) && ready.length > 0) {
      const list = [...ready];
      if (list.every((line) => typeof line === "string" && line.trim() !== "" && !/[\r\n]/.test(line))) {
        return Promise.resolve(list);
      }
    }
  } catch {
    // Only the optional peek failed. Preserve the authoritative read's result or rejection.
  }
  return native.allowedRelays();
}
/**
 * Drops the direct addresses a node told this phone (they make the next dial race the node's LAN/overlay addresses
 * beside the relays). Call it when the phone unpairs the node; a node that refuses this phone (4401) is forgotten
 * on its own.
 */
export function forgetDirectAddrs(nodeId: string): Promise<void> {
  if (typeof nodeId !== "string" || !nodeId) throw new TypeError("nodeId is required");
  return native.forgetDirectAddrs(nodeId);
}
/** Drops every node's direct addresses (sign-out or reset). */
export function clearDirectAddrs(): Promise<void> { return native.clearDirectAddrs(); }
/**
 * The sign-out forget (penbridge ForgetDirectAddrsStoredBefore): drops what the node told this phone up to atMs (Unix
 * ms), or later to a dial begun by then, and fences every dial begun before, so a forget that runs late leaves what a
 * new pairing learned afterwards. An older native build has no fenced forget: it rejects, and nothing is forgotten
 * (an unfenced forget there could erase what a new pairing learned).
 */
export function forgetDirectAddrsStoredBefore(nodeId: string, atMs: number): Promise<void> {
  if (typeof nodeId !== "string" || !nodeId) throw new TypeError("nodeId is required");
  if (!Number.isSafeInteger(atMs) || atMs < 0) throw new TypeError("atMs must be a Unix time in ms");
  return typeof native.forgetDirectAddrsStoredBefore === "function"
    ? native.forgetDirectAddrsStoredBefore(nodeId, atMs)
    : Promise.reject(new Error("this native build has no fenced direct-address forget"));
}
/** The winning path of an open socket ("" when unknown, also on a native build without it). */
export async function socketPath(id: string): Promise<SocketPathKind> {
  if (typeof native.socketPath !== "function") return "";
  const path = await native.socketPath(id);
  return path === "direct" || path === "relay" ? path : "";
}
/** Whether an interface of this phone holds a Tailscale address; null when the native build cannot tell. A hint only. */
export async function localTailnet(): Promise<boolean | null> {
  return typeof native.localTailnet === "function" ? native.localTailnet() : null;
}
/** After a network path change: every node's direct candidates get their head start again; MagicDNS names resolve anew. */
export function forgetRelayWinners(): Promise<void> {
  return typeof native.forgetRelayWinners === "function" ? native.forgetRelayWinners() : Promise.resolve();
}
/** The person asked to try one machine's direct path again. */
export function forgetNodeRelayWinner(nodeId: string): Promise<void> {
  if (typeof nodeId !== "string" || !nodeId) throw new TypeError("nodeId is required");
  return typeof native.forgetNodeRelayWinner === "function" ? native.forgetNodeRelayWinner(nodeId) : Promise.resolve();
}
/** The latest native path summary, or null before the first path or on a build without the monitor. */
export async function networkPathSummary(): Promise<string | null> {
  return typeof native.networkPathSummary === "function" ? ((await native.networkPathSummary()) ?? null) : null;
}
/** Native path changes (VPN and Tailscale included). */
export function addNetworkPathListener(listener: (event: NetworkPathEvent) => void): Subscription {
  return native.addListener("onNetworkPathChanged", listener);
}
const LAN_PERMISSIONS = new Set(["unknown", "granted", "denied"]);
const LAN_RESULTS = new Set(["", "resolved", "timeout", "unusable", "denied"]);
/** LAN discovery's view of one node; null on a native build without discovery diagnostics (older builds). */
export async function lanDiscoveryStatus(nodeId: string): Promise<LanDiscoveryStatus | null> {
  if (typeof nodeId !== "string" || !nodeId) throw new TypeError("nodeId is required");
  if (typeof native.lanDiscoveryStatus !== "function") return null;
  const raw = await native.lanDiscoveryStatus(nodeId);
  return {
    permission: LAN_PERMISSIONS.has(String(raw.permission)) ? (raw.permission as LanDiscoveryStatus["permission"]) : "unknown",
    browsing: raw.browsing === true,
    advertised: raw.advertised === true,
    resolved: raw.resolved === true,
    lastResult: LAN_RESULTS.has(String(raw.lastResult ?? "")) ? ((raw.lastResult ?? "") as LanDiscoveryStatus["lastResult"]) : "",
  };
}
/** A new direct address resolved on the LAN for a node; nothing on a native build without the event. */
// Snapshot at dial time so a probe triggered by a LAN event sees current OS candidates.
export function lanCandidates(nodeId: string): string[] {
  return (native.lanCandidates?.(nodeId) ?? "").split("\n").filter(Boolean);
}

export function addLanCandidateListener(listener: (event: LanCandidateEvent) => void): Subscription {
  if (typeof native.lanDiscoveryStatus !== "function") return { remove() {} };
  return native.addListener("onLanCandidateResolved", (event) => {
    if (typeof event?.nodeId === "string" && event.nodeId) listener({ nodeId: event.nodeId });
  });
}
/**
 * The app has been in the background for elapsedMs (Android, at the background release deadlines). Android pauses
 * JS timers with the host, so the background socket releases also run on these marks; nothing arrives on iOS.
 */
export function addBackgroundQuiesceListener(listener: (event: BackgroundQuiesceEvent) => void): Subscription {
  return native.addListener("onBackgroundQuiesce", (event) => {
    const elapsedMs = event?.elapsedMs;
    if (typeof elapsedMs === "number" && Number.isFinite(elapsedMs) && elapsedMs >= 0) listener({ elapsedMs });
  });
}
export function pair(options: PairOptions) { checkNode(options); checkKey(options.inviteSecret, 32); return open(options.requestId, () => native.pair(options)); }
export function pairRequest(id: string, method: "GET" | "POST", path: string, body: string, timeoutMs: number) {
  checkTimeout(timeoutMs);
  if (!path.startsWith("/") || path.startsWith("//")) throw new TypeError("invalid path");
  return native.pairRequest(id, method, path, body, timeoutMs);
}
export const closePairing = (id: string) => native.closePairing(id);

const MAX_HTTP_FETCH_BYTES = 256 * 1024 * 1024;
const HTTP_HEADER_TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
const FORBIDDEN_HTTP_HEADERS = new Set([
  "host",
  "origin",
  "cookie",
  "transfer-encoding",
  "content-length",
  "connection",
  "upgrade",
  "proxy-connection",
  "te",
]);

function checkHttpPath(path: string): void {
  if (
    typeof path !== "string" ||
    !path.startsWith("/") ||
    path.startsWith("//") ||
    /[\r\n\0]/.test(path)
  ) {
    throw new TypeError("invalid path");
  }
}

function checkFilePath(value: string, label: string): void {
  if (typeof value !== "string" || value.trim() === "" || /[\r\n\0]/.test(value)) {
    throw new TypeError(`invalid ${label}`);
  }
}

function sanitizeHttpHeaders(headers: Record<string, string> | undefined): Record<string, string> | undefined {
  if (headers === undefined) return undefined;
  const clean: Record<string, string> = {};
  for (const [name, value] of Object.entries(headers)) {
    if (!HTTP_HEADER_TOKEN.test(name)) {
      throw new TypeError(`invalid header name: ${name}`);
    }
    if (FORBIDDEN_HTTP_HEADERS.has(name.toLowerCase())) {
      throw new TypeError(`forbidden header name: ${name}`);
    }
    if (typeof value !== "string" || /[\r\n\0]/.test(value)) {
      throw new TypeError(`invalid header value for ${name}`);
    }
    clean[name] = value;
  }
  return clean;
}

export function fetchToSink(options: FetchToSinkOptions): Promise<FetchToSinkResult> {
  checkNode(options);
  checkOwnerTag(options);
  checkHttpPath(options.path);
  checkFilePath(options.sinkPath, "sinkPath");
  const method = options.method ?? "GET";
  if (method !== "GET" && method !== "HEAD") {
    throw new TypeError("fetchToSink method must be GET or HEAD");
  }
  if (
    options.maxBytes !== undefined &&
    (!Number.isInteger(options.maxBytes) || options.maxBytes < 1 || options.maxBytes > MAX_HTTP_FETCH_BYTES)
  ) {
    throw new RangeError(`maxBytes must be 1..${MAX_HTTP_FETCH_BYTES}`);
  }
  const headers = sanitizeHttpHeaders(options.headers);
  return open(options.requestId, () =>
    native.fetchToSink({
      ...options,
      method,
      ...(headers !== undefined ? { headers } : {}),
      ...(options.keepPartial !== undefined ? { keepPartial: options.keepPartial } : {}),
      ...(options.appendOn206 !== undefined ? { appendOn206: options.appendOn206 } : {}),
    }),
  );
}

export function upload(options: UploadOptions): Promise<UploadResult> {
  checkNode(options);
  checkOwnerTag(options);
  checkHttpPath(options.path);
  const method = options.method ?? "POST";
  if (method !== "POST" && method !== "PUT" && method !== "PATCH") {
    throw new TypeError("upload method must be POST, PUT, or PATCH");
  }
  const payloadKinds = [
    options.sourcePath !== undefined,
    options.bodyBase64 !== undefined,
    options.bodyText !== undefined,
  ].filter(Boolean).length;
  if (payloadKinds > 1) {
    throw new TypeError("specify at most one of sourcePath, bodyBase64, or bodyText");
  }
  if (options.sourcePath !== undefined) {
    checkFilePath(options.sourcePath, "sourcePath");
  }
  if (options.bodyBase64 !== undefined && typeof options.bodyBase64 !== "string") {
    throw new TypeError("bodyBase64 must be a string");
  }
  if (options.bodyText !== undefined && typeof options.bodyText !== "string") {
    throw new TypeError("bodyText must be a string");
  }
  const headers = sanitizeHttpHeaders(options.headers);
  return open(options.requestId, () =>
    native.upload({
      ...options,
      method,
      ...(headers !== undefined ? { headers } : {}),
    }),
  );
}

export function isMediaProxyAvailable(): boolean {
  return typeof native.registerMediaProxyRoute === "function";
}

/**
 * Drops every idle pooled HTTP tunnel session (fetchToSink, upload) so the next request dials fresh, and keeps the
 * sessions busy right now from going back to the pool. Call it after a long background stay or a network path change:
 * the OS may have killed the sockets without the sessions noticing yet. Resolves to the number of idle sessions closed,
 * 0 on a native binary without the pool.
 */
export function evictPenTunnelSessions(): Promise<number> {
  if (typeof native.evictPenTunnelSessions !== "function") return Promise.resolve(0);
  return native.evictPenTunnelSessions();
}

/**
 * Closes the idle pooled HTTP sessions this phone key holds at nodeId (mobile Pen L2-E): a dial on the Rust transport
 * that needs a phone slot of its own calls it first when this process made Go dials. Other keys' sessions stay. A
 * native binary without it resolves at once.
 */
export function closeIdleTunnelSessionsForNode(noiseKey: string, nodeId: string): Promise<void> {
  if (typeof native.closeIdleTunnelSessionsForNode !== "function") return Promise.resolve();
  return native.closeIdleTunnelSessionsForNode(noiseKey, nodeId);
}

export function registerMediaProxyRoute(options: MediaProxyRouteOptions): Promise<string> {
  checkNode(options);
  checkHttpPath(options.path);
  checkOwnerTag(options);
  if (typeof native.registerMediaProxyRoute !== "function") {
    return Promise.reject(new Error("Native Pen media proxy is unavailable in this binary."));
  }
  return native.registerMediaProxyRoute(options);
}

/** Whether this native build has all three owner-generation calls (a partial set counts as none). */
export function penOwnerApisAvailable(): boolean {
  return (
    typeof native.penOwnerGeneration === "function" &&
    typeof native.commitPenOwnerRetirement === "function" &&
    typeof native.sweepPenOwner === "function"
  );
}

function checkOwnerName(owner: string): void {
  if (typeof owner !== "string" || owner === "" || owner.length > 128 || /[^!-~]/.test(owner)) {
    throw new TypeError("invalid owner");
  }
}

function ownerApis() {
  if (!penOwnerApisAvailable()) throw new Error("this native build has no owner generations");
  return native as Required<Pick<NativePen, "penOwnerGeneration" | "commitPenOwnerRetirement" | "sweepPenOwner">>;
}

/**
 * The owner's current generation (1 or more; 0 when native refused the name or its owner table is full: a request
 * tagged with 0 is refused). Read it before the phone key: a request made with the key carries it as ownerGen.
 */
export async function penOwnerGeneration(owner: string): Promise<number> {
  checkOwnerName(owner);
  return ownerApis().penOwnerGeneration(owner);
}

/**
 * Retires the owner's current generation and resolves to the new one (0: not committed). Every native check refuses
 * the older generations from then on. Call it after the owner's phone key was deleted.
 */
export async function commitPenOwnerRetirement(owner: string): Promise<number> {
  checkOwnerName(owner);
  return ownerApis().commitPenOwnerRetirement(owner);
}

/** Stops the owner's requests, pooled sessions, media routes and streams of generations below belowGen. */
export async function sweepPenOwner(owner: string, belowGen: number): Promise<number> {
  checkOwnerName(owner);
  if (!Number.isSafeInteger(belowGen) || belowGen < 1) throw new TypeError("belowGen must be a generation");
  return ownerApis().sweepPenOwner(owner, belowGen);
}

export function unregisterMediaProxyRoute(routeUrl: string): Promise<void> {
  if (typeof native.unregisterMediaProxyRoute !== "function") {
    return Promise.resolve();
  }
  return native.unregisterMediaProxyRoute(routeUrl);
}

export function openSocket(options: SocketOptions) {
  checkNode(options);
  if (!options.path.startsWith("/") || options.path.startsWith("//")) throw new TypeError("invalid path");
  const { purpose = "machine", racer = false, ...nativeOptions } = options;
  const inFlightPool = purpose === "pairing" ? inFlightPairingSocketOpens : inFlightSocketOpens;
  const activePool = purpose === "pairing" ? activePairingSockets : activeSockets;
  const cap = purpose === "pairing" ? MAX_PAIRING_SOCKETS : MAX_ACTIVE_SOCKETS;
  // One racer may stand beside a full machine pool (cap + 1 in all); a pairing socket never races.
  const limit = racer && purpose === "machine" ? cap + 1 : cap;
  const shouldEnforceLimit = purpose === "pairing" || isMachineSocketCapEnforced();
  if (shouldEnforceLimit && activePool.size + inFlightPool.size >= limit) {
    throw new RangeError(
      purpose === "pairing"
        ? `active Pen pairing socket limit reached (max ${limit})`
        : `active Pen socket limit reached (max ${limit})`,
    );
  }
  inFlightPool.add(options.requestId);
  try {
    return open(options.requestId, () => native.openSocket(nativeOptions)).then(
      (socketId) => {
        inFlightPool.delete(options.requestId);
        if (!closed.has(socketId)) {
          activePool.add(socketId);
        }
        return socketId;
      },
      (error: unknown) => {
        inFlightPool.delete(options.requestId);
        throw error;
      },
    );
  } catch (error) {
    inFlightPool.delete(options.requestId);
    throw error;
  }
}
export function sendText(id: string, text: string): Promise<void> {
  return enqueueFrame(id, text, false);
}
export function sendSpeech(id: string, pcm: string): Promise<void> {
  return enqueueFrame(id, pcm, true);
}
function enqueueFrame(id: string, text: string, speech: boolean): Promise<void> {
  const byteLength = utf8Length(text);
  const queued = outboundQueuedBytes.get(id) ?? 0;
  if (queued + byteLength > MAX_QUEUED_CHARS) {
    return Promise.reject(new RangeError("outbound socket queue exceeded 8 MiB limit"));
  }
  outboundQueuedBytes.set(id, queued + byteLength);
  const runSend = (): Promise<void> =>
    (speech ? native.sendSpeech(id, text) : native.sendText(id, text)).finally(() => {
      const current = outboundQueuedBytes.get(id);
      if (current === undefined) return;
      const remaining = current - byteLength;
      if (remaining <= 0) outboundQueuedBytes.delete(id);
      else outboundQueuedBytes.set(id, remaining);
    });
  // Start immediately when idle, but always record the in-flight send in outboundChains so later
  // frames never jump ahead of an earlier frame before it settles (strict FIFO ordering).
  const previous = outboundChains.get(id);
  const nextChain = previous === undefined ? runSend() : previous.then(runSend, runSend);
  const tracked = nextChain.then(
    () => {
      if (outboundChains.get(id) === tracked) outboundChains.delete(id);
    },
    () => {
      if (outboundChains.get(id) === tracked) outboundChains.delete(id);
    },
  );
  outboundChains.set(id, tracked);
  return nextChain;
}
/** Bytes of a string as UTF-8, without TextEncoder (counts surrogate pairs as 4 bytes). */
function utf8Length(value: string): number {
  let bytes = 0;
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    if (code < 0x80) bytes += 1;
    else if (code < 0x800) bytes += 2;
    else if (code >= 0xd800 && code <= 0xdbff && i + 1 < value.length) { bytes += 4; i++; }
    else bytes += 3;
  }
  return bytes;
}
/** Same rule as the browser WebSocket.close: 1000 or 3000-4999, reason at most 123 UTF-8 bytes. */
export function closeSocket(id: string, code: number, reason: string) {
  if (!Number.isInteger(code) || (code !== 1000 && (code < 3000 || code > 4999))) throw new RangeError("close code must be 1000 or 3000-4999");
  if (typeof reason !== "string" || utf8Length(reason) > 123) throw new RangeError("close reason must be at most 123 UTF-8 bytes");
  activeSockets.delete(id);
  activePairingSockets.delete(id);
  outboundQueuedBytes.delete(id);
  outboundChains.delete(id);
  // As a browser WebSocket after close(): no more messages. What waited for a listener is dropped, so a socket closed
  // before anyone listened (a resume-race loser, a pairing probe) leaves nothing queued behind it.
  pendingMessages.delete(id);
  markAppClosed(id);
  return native.closeSocket(id, code, reason);
}

// Per-socket event routing. Messages that arrive before a message listener are queued (bounded); a close is held until
// every queued message was handed to a listener, so a listener never sees the close before earlier messages. Each socket
// gets exactly one close event: the first one wins, later native closes for it are dropped.
const messageListeners = new Map<string, Set<(event: SocketMessage) => void>>();
const closeListeners = new Map<string, Set<(event: SocketClose) => void>>();
const pendingMessages = new Map<string, { events: SocketMessage[]; bytes: number }>();
const pendingCloses = new Map<string, SocketClose>();
const MAX_CLOSED_HISTORY = 256;
const closed = new Set<string>();
/** Sockets the app closed whose native close has not arrived yet (bounded like the closed history). */
const appClosed = new Set<string>();
// Bounded 8 MiB per-socket receive queue (UTF-8 byte cap, 64 KiB backpressure watermark).
const maxQueuedBytes = MAX_QUEUED_CHARS;

function markAppClosed(id: string): void {
  if (closed.has(id)) return;
  appClosed.delete(id);
  appClosed.add(id);
  if (appClosed.size > MAX_CLOSED_HISTORY) {
    const oldest = appClosed.values().next();
    if (!oldest.done) appClosed.delete(oldest.value);
  }
}

function markClosed(id: string): void {
  if (closed.has(id)) return;
  closed.add(id);
  if (closed.size > MAX_CLOSED_HISTORY) {
    for (const candidate of closed) {
      if (closed.size <= MAX_CLOSED_HISTORY) break;
      // Never evict an entry whose close event has not yet been delivered to a listener.
      if (pendingCloses.has(candidate)) continue;
      closed.delete(candidate);
    }
  }
}

export function closedSocketHistorySize(): number {
  return closed.size;
}

function flushClose(id: string): void {
  const event = pendingCloses.get(id);
  if (!event || pendingMessages.get(id)?.events.length) return;
  const listeners = closeListeners.get(id);
  if (!listeners?.size) return;
  pendingCloses.delete(id);
  listeners.forEach((listener) => listener(event));
}
function deliverClose(event: SocketClose): void {
  if (closed.has(event.socketId)) return;
  markClosed(event.socketId);
  const closedByApp = appClosed.delete(event.socketId);
  activeSockets.delete(event.socketId);
  activePairingSockets.delete(event.socketId);
  outboundQueuedBytes.delete(event.socketId);
  outboundChains.delete(event.socketId);
  // Nobody will listen to a socket the app closed without listening to it: do not hold its close.
  if (closedByApp && !closeListeners.get(event.socketId)?.size) return;
  pendingCloses.set(event.socketId, event);
  flushClose(event.socketId);
}

function deliverMessage(event: SocketMessage): void {
  if (closed.has(event.socketId) || appClosed.has(event.socketId)) return;
  const listeners = messageListeners.get(event.socketId);
  if (listeners?.size && !pendingMessages.get(event.socketId)?.events.length) {
    listeners.forEach((listener) => listener(event));
    return;
  }
  const queue = pendingMessages.get(event.socketId) ?? { events: [], bytes: 0 };
  const byteLength = utf8Length(event.text);
  if (queue.bytes + byteLength > maxQueuedBytes) {
    pendingMessages.delete(event.socketId);
    activeSockets.delete(event.socketId);
    activePairingSockets.delete(event.socketId);
    const failure: SocketClose = { socketId: event.socketId, code: 1009, reason: "", clean: false, error: "socket message queue exceeded limit" };
    // Mark closed first so the native close that follows is not a second event; report once the close request settles.
    markClosed(event.socketId);
    const report = (detail?: string) => {
      pendingCloses.set(event.socketId, detail ? { ...failure, error: `${failure.error}: ${detail}` } : failure);
      flushClose(event.socketId);
    };
    void native.closeSocket(event.socketId, 1009, "receive queue exceeded").then(() => report(), (error: unknown) => report(String(error)));
    return;
  }
  queue.events.push(event); queue.bytes += byteLength;
  pendingMessages.set(event.socketId, queue);
}

native.addListener("onSocketMessage", (event) => deliverMessage(event));
native.addListener("onSocketMessages", (batch) => {
  if (!batch || !Array.isArray(batch.texts) || closed.has(batch.socketId)) return;
  for (const text of batch.texts) {
    if (closed.has(batch.socketId)) break;
    deliverMessage({ socketId: batch.socketId, text });
  }
});
native.addListener("onSocketClose", (event) => deliverClose(event));

export function onSocketMessage(id: string, listener: (event: SocketMessage) => void): Subscription {
  let listeners = messageListeners.get(id);
  if (!listeners) messageListeners.set(id, listeners = new Set());
  listeners.add(listener);
  const queued = pendingMessages.get(id)?.events ?? [];
  pendingMessages.delete(id);
  for (const event of queued) {
    listener(event);
  }
  flushClose(id);
  return { remove() { listeners.delete(listener); if (!listeners.size) messageListeners.delete(id); } };
}
export function onSocketClose(id: string, listener: (event: SocketClose) => void): Subscription {
  let listeners = closeListeners.get(id);
  if (!listeners) closeListeners.set(id, listeners = new Set());
  listeners.add(listener);
  flushClose(id);
  return { remove() { listeners.delete(listener); if (!listeners.size) closeListeners.delete(id); } };
}

// The Rust client core's heartbeat (GoatPenRs, absent unless that module is in the build). Frames it keeps never arrive
// as messages, so each socket's own heartbeat keeps that socket counted as alive; it never touches another socket.
interface NativePenRs {
  addListener(event: "onTransportActivity", listener: (value: unknown) => void): Subscription;
}
const transportActivityListeners = new Map<string, Set<(event: TransportActivity) => void>>();
let penRs: NativePenRs | null | undefined;

function count(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : 0;
}

function deliverTransportActivity(raw: unknown): void {
  if (typeof raw !== "object" || raw === null) return;
  const event = raw as { readonly socketId?: unknown; readonly sequence?: unknown; readonly frames?: unknown; readonly bytes?: unknown };
  // An event that names no socket touches none (an engine shared by sockets would keep a dead host alive).
  if (typeof event.socketId !== "string" || event.socketId.length === 0) return;
  const listeners = transportActivityListeners.get(event.socketId);
  if (!listeners?.size) return;
  const activity: TransportActivity = {
    socketId: event.socketId,
    sequence: count(event.sequence),
    frames: count(event.frames),
    bytes: count(event.bytes),
  };
  for (const listener of [...listeners]) listener(activity);
}

/** Calls listener with socket `id`'s heartbeats only. Without the Rust client core in the build nothing ever arrives. */
export function onTransportActivity(id: string, listener: (event: TransportActivity) => void): Subscription {
  if (penRs === undefined) {
    penRs = requireOptionalNativeModule<NativePenRs>("GoatPenRs");
    penRs?.addListener("onTransportActivity", deliverTransportActivity);
  }
  if (penRs === null) return { remove() {} };
  let listeners = transportActivityListeners.get(id);
  if (!listeners) transportActivityListeners.set(id, listeners = new Set());
  listeners.add(listener);
  return { remove() { listeners.delete(listener); if (!listeners.size) transportActivityListeners.delete(id); } };
}

// Account Room event routing with bounded early-event buffering per roomId.
const MAX_PENDING_ROOM_EVENTS = 64;
const MAX_STOPPED_ROOMS = 1024;
const activeAccountRooms = new Set<string>();
const stoppedAccountRooms = new Set<string>();
const roomPresenceListeners = new Map<string, Set<(event: AccountRoomPresenceEvent) => void>>();
const roomStateListeners = new Map<string, Set<(event: AccountRoomStateEvent) => void>>();
const roomErrorListeners = new Map<string, Set<(event: AccountRoomErrorEvent) => void>>();
const pendingRoomPresence = new Map<string, AccountRoomPresenceEvent[]>();
const pendingRoomStates = new Map<string, AccountRoomStateEvent[]>();
const pendingRoomErrors = new Map<string, AccountRoomErrorEvent[]>();

function markAccountRoomStopped(roomId: string): void {
  activeAccountRooms.delete(roomId);
  if (stoppedAccountRooms.size >= MAX_STOPPED_ROOMS) {
    const oldest = stoppedAccountRooms.values().next();
    if (!oldest.done) stoppedAccountRooms.delete(oldest.value);
  }
  stoppedAccountRooms.add(roomId);
}

function pushBounded<T>(store: Map<string, T[]>, id: string, event: T): void {
  const queue = store.get(id) ?? [];
  if (queue.length >= MAX_PENDING_ROOM_EVENTS) queue.shift();
  queue.push(event);
  store.set(id, queue);
}

function tryParseSnapshot(snapshotJson: string): AccountRoomPresenceSnapshot | undefined {
  try {
    const parsed = JSON.parse(snapshotJson) as AccountRoomPresenceSnapshot;
    if (parsed && typeof parsed.accountId === "string" && Array.isArray(parsed.nodes)) {
      return parsed;
    }
  } catch {
    // Preserve raw snapshotJson even if parsing fails.
  }
  return undefined;
}

native.addListener("onAccountRoomPresence", (raw) => {
  if (stoppedAccountRooms.has(raw.roomId)) return;
  const event: AccountRoomPresenceEvent = {
    roomId: raw.roomId,
    snapshotJson: raw.snapshotJson,
    snapshot: tryParseSnapshot(raw.snapshotJson),
  };
  const listeners = roomPresenceListeners.get(raw.roomId);
  if (listeners?.size) {
    listeners.forEach((listener) => listener(event));
    return;
  }
  pushBounded(pendingRoomPresence, raw.roomId, event);
});

native.addListener("onAccountRoomState", (event) => {
  if (stoppedAccountRooms.has(event.roomId)) return;
  const listeners = roomStateListeners.get(event.roomId);
  if (listeners?.size) {
    listeners.forEach((listener) => listener(event));
    return;
  }
  pushBounded(pendingRoomStates, event.roomId, event);
});

native.addListener("onAccountRoomError", (event) => {
  if (stoppedAccountRooms.has(event.roomId)) return;
  const listeners = roomErrorListeners.get(event.roomId);
  if (listeners?.size) {
    listeners.forEach((listener) => listener(event));
    return;
  }
  pushBounded(pendingRoomErrors, event.roomId, event);
});

export function onAccountRoomPresence(roomId: string, listener: (event: AccountRoomPresenceEvent) => void): Subscription {
  let listeners = roomPresenceListeners.get(roomId);
  if (!listeners) roomPresenceListeners.set(roomId, listeners = new Set());
  listeners.add(listener);
  const queued = pendingRoomPresence.get(roomId) ?? [];
  pendingRoomPresence.delete(roomId);
  for (const event of queued) listener(event);
  return { remove() { listeners.delete(listener); if (!listeners.size) roomPresenceListeners.delete(roomId); } };
}

export function onAccountRoomState(roomId: string, listener: (event: AccountRoomStateEvent) => void): Subscription {
  let listeners = roomStateListeners.get(roomId);
  if (!listeners) roomStateListeners.set(roomId, listeners = new Set());
  listeners.add(listener);
  const queued = pendingRoomStates.get(roomId) ?? [];
  pendingRoomStates.delete(roomId);
  for (const event of queued) listener(event);
  return { remove() { listeners.delete(listener); if (!listeners.size) roomStateListeners.delete(roomId); } };
}

export function onAccountRoomError(roomId: string, listener: (event: AccountRoomErrorEvent) => void): Subscription {
  let listeners = roomErrorListeners.get(roomId);
  if (!listeners) roomErrorListeners.set(roomId, listeners = new Set());
  listeners.add(listener);
  const queued = pendingRoomErrors.get(roomId) ?? [];
  pendingRoomErrors.delete(roomId);
  for (const event of queued) listener(event);
  return { remove() { listeners.delete(listener); if (!listeners.size) roomErrorListeners.delete(roomId); } };
}

export function subscribeAccountRoom(options: SubscribeAccountRoomOptions): Promise<string> {
  checkKey(options.noiseKey, 32);
  checkAccountId(options.accountId);
  checkKey(options.roomKey, 32);
  if (typeof options.relayUrl !== "string" || options.relayUrl.trim() === "") throw new TypeError("relayUrl is required");
  return native.subscribeAccountRoom({
    noiseKey: options.noiseKey,
    accountId: options.accountId,
    roomKey: options.roomKey,
    relayUrl: options.relayUrl.trim(),
    ...(options.entitlement ? { entitlement: options.entitlement } : {}),
  }).then((roomId) => {
    stoppedAccountRooms.delete(roomId);
    activeAccountRooms.add(roomId);
    return roomId;
  });
}

export function publishAccountRoomPresence(roomId: string, nodeId: string, name: string, online: boolean, relay: string): Promise<void> {
  if (!roomId || !nodeId) throw new TypeError("roomId and nodeId are required");
  return native.publishAccountRoomPresence(roomId, nodeId, name, online, relay);
}

export function updateAccountRoomNetworkState(roomId: string, state: AccountRoomNetworkState): Promise<void> {
  if (!roomId) throw new TypeError("roomId is required");
  if (!VALID_NETWORK_STATES.has(state)) throw new TypeError(`invalid account room network state: ${String(state)}`);
  return native.updateAccountRoomNetworkState(roomId, state);
}

/** Broadcasts a network or app-lifecycle state transition to every currently active account room subscription. */
export async function updateActiveAccountRoomsNetworkState(state: AccountRoomNetworkState): Promise<void> {
  if (!VALID_NETWORK_STATES.has(state)) throw new TypeError(`invalid account room network state: ${String(state)}`);
  if (activeAccountRooms.size === 0) return;
  await Promise.allSettled(
    Array.from(activeAccountRooms, (roomId) => native.updateAccountRoomNetworkState(roomId, state)),
  );
}

export function accountRoomSnapshot(roomId: string): Promise<AccountRoomPresenceSnapshot> {
  if (!roomId) throw new TypeError("roomId is required");
  return native.accountRoomSnapshot(roomId).then((raw) => tryParseSnapshot(raw) ?? { accountId: "", nodes: [] });
}

export function stopAccountRoom(roomId: string): Promise<void> {
  if (!roomId) throw new TypeError("roomId is required");
  markAccountRoomStopped(roomId);
  pendingRoomPresence.delete(roomId);
  pendingRoomStates.delete(roomId);
  pendingRoomErrors.delete(roomId);
  roomPresenceListeners.delete(roomId);
  roomStateListeners.delete(roomId);
  roomErrorListeners.delete(roomId);
  return native.stopAccountRoom(roomId);
}

// Push Device Registration & Silent Badge Sync
// A relay entitlement is a compact JWT (Pen relays accept at most 8192 bytes). The error never quotes the value.
const ENTITLEMENT = /^[A-Za-z0-9_.-]*$/;
function checkEntitlement(entitlement: string | undefined): string {
  if (entitlement === undefined) return "";
  if (typeof entitlement !== "string" || entitlement.length > 8192 || !ENTITLEMENT.test(entitlement)) {
    throw new TypeError("invalid relay entitlement");
  }
  return entitlement;
}

export function registerPushDevice(options: RegisterPushDeviceOptions): Promise<PushRegistrationResult> {
  checkKey(options.noiseKey, 32);
  checkHttpBaseUrl(options.baseUrl, "push baseUrl");
  checkAccountId(options.accountId);
  checkDeviceId(options.deviceId);
  if (options.platform !== "ios" && options.platform !== "android") throw new TypeError("platform must be ios or android");
  if (typeof options.pushToken !== "string" || options.pushToken.length === 0 || options.pushToken.length > 512) throw new TypeError("invalid pushToken");
  const environment = options.environment ?? "production";
  if (environment !== "production" && environment !== "sandbox") throw new TypeError("environment must be production or sandbox");
  const entitlement = checkEntitlement(options.entitlement);
  const timeoutMs = checkTimeout(options.timeoutMs);
  return native.registerPushDevice({
    noiseKey: options.noiseKey,
    baseUrl: options.baseUrl.trim(),
    accountId: options.accountId,
    deviceId: options.deviceId,
    platform: options.platform,
    pushToken: options.pushToken,
    environment,
    entitlement,
    timeoutMs,
  });
}

export function unregisterPushDevice(options: UnregisterPushDeviceOptions): Promise<void> {
  checkKey(options.noiseKey, 32);
  checkHttpBaseUrl(options.baseUrl, "push baseUrl");
  checkAccountId(options.accountId);
  checkDeviceId(options.deviceId);
  const entitlement = checkEntitlement(options.entitlement);
  const timeoutMs = checkTimeout(options.timeoutMs);
  return native.unregisterPushDevice({
    noiseKey: options.noiseKey,
    baseUrl: options.baseUrl.trim(),
    accountId: options.accountId,
    deviceId: options.deviceId,
    entitlement,
    timeoutMs,
  });
}

export function encodeSilentBadgeSync(input: SilentBadgeSyncInput): Promise<string> {
  checkAccountId(input.accountId);
  if (!Number.isInteger(input.unreadCount) || input.unreadCount < 0 || input.unreadCount > 1000000) throw new RangeError("unreadCount out of range");
  if (!Number.isInteger(input.needsYouCount) || input.needsYouCount < 0 || input.needsYouCount > 1000000) throw new RangeError("needsYouCount out of range");
  if (!Number.isInteger(input.seq) || input.seq < 0) throw new RangeError("seq must be non-negative integer");
  if (!Number.isInteger(input.sentAtMs) || input.sentAtMs <= 0) throw new RangeError("sentAtMs must be positive integer");
  return native.encodeSilentBadgeSync(input);
}

export function decodeSilentBadgeSync(rawJson: string): Promise<SilentBadgeSync> {
  if (typeof rawJson !== "string" || rawJson.length === 0 || utf8Length(rawJson) > 4096) throw new RangeError("silent badge sync payload size out of bounds");
  return native.decodeSilentBadgeSync(rawJson);
}

// Sleep Ingress (P-256 + Relay-Hosted Sealed Queue)
export function createSleepIngress(maxDepth = 64, maxPayload = 16384): Promise<SleepIngressHandle> {
  if (!Number.isInteger(maxDepth) || maxDepth < 1 || maxDepth > 256) throw new RangeError("maxDepth must be 1..256");
  if (!Number.isInteger(maxPayload) || maxPayload < 1 || maxPayload > 65536) throw new RangeError("maxPayload must be 1..65536");
  return native.createSleepIngress(maxDepth, maxPayload);
}

export function restoreSleepIngress(privateKey: string, maxDepth = 64, maxPayload = 16384): Promise<RestoredSleepIngressHandle> {
  checkKey(privateKey, 32);
  if (!Number.isInteger(maxDepth) || maxDepth < 1 || maxDepth > 256) throw new RangeError("maxDepth must be 1..256");
  if (!Number.isInteger(maxPayload) || maxPayload < 1 || maxPayload > 65536) throw new RangeError("maxPayload must be 1..65536");
  return native.restoreSleepIngress(privateKey, maxDepth, maxPayload);
}

/** Version 2 supports leased digest IDs, queue-bound ACK and exported replay state. */
export function sleepIngressAckVersion(): Promise<number> {
  return native.sleepIngressAckVersion?.() ?? Promise.resolve(1);
}

/** Contains private key material. Store securely after ACK; replay history is capped at 4096 digests and 30 days. */
export function exportSleepIngressState(handleId: string): Promise<string> {
  if (!handleId) throw new TypeError("handleId is required");
  if (!native.exportSleepIngressState) throw new Error("sleep ingress ACK v2 is unavailable");
  return native.exportSleepIngressState(handleId);
}

export function restoreSleepIngressState(state: string, maxDepth = 64, maxPayload = 16384): Promise<RestoredSleepIngressHandle> {
  checkBase64Url(state, "sleep ingress state");
  if (!Number.isInteger(maxDepth) || maxDepth < 1 || maxDepth > 256) throw new RangeError("maxDepth must be 1..256");
  if (!Number.isInteger(maxPayload) || maxPayload < 1 || maxPayload > 65536) throw new RangeError("maxPayload must be 1..65536");
  if (!native.exportSleepIngressState) throw new Error("sleep ingress ACK v2 is unavailable");
  return native.restoreSleepIngress(state, maxDepth, maxPayload);
}

export function setSleepIngressLeaseDuration(handleId: string, durationMs: number): Promise<void> {
  if (!handleId) throw new TypeError("handleId is required");
  if (!Number.isInteger(durationMs) || durationMs < 0 || durationMs > 3600000) throw new RangeError("durationMs must be 0..3600000");
  if (!native.setSleepIngressLeaseDuration) throw new Error("sleep ingress ACK v2 is unavailable");
  return native.setSleepIngressLeaseDuration(handleId, durationMs);
}

export function releaseSleepIngressLease(handleId: string, digest: string): Promise<void> {
  if (!handleId) throw new TypeError("handleId is required");
  checkKey(digest, 32);
  if (!native.releaseSleepIngressLease) throw new Error("sleep ingress ACK v2 is unavailable");
  return native.releaseSleepIngressLease(handleId, digest);
}

export function addSleepIngressTrustedSender(handleId: string, ed25519Pub: string): Promise<void> {
  if (!handleId) throw new TypeError("handleId is required");
  checkKey(ed25519Pub, 32);
  return native.addSleepIngressTrustedSender(handleId, ed25519Pub);
}

export function setSleepIngressRequireAuth(handleId: string, require: boolean): Promise<void> {
  if (!handleId) throw new TypeError("handleId is required");
  return native.setSleepIngressRequireAuth(handleId, require);
}

export function enqueueSleepIngressEnvelope(handleId: string, envelope: string): Promise<void> {
  if (!handleId) throw new TypeError("handleId is required");
  checkBase64Url(envelope, "envelope");
  return native.enqueueSleepIngressEnvelope(handleId, envelope);
}

export function openSleepIngressEnvelope(handleId: string, envelope: string): Promise<string> {
  if (!handleId) throw new TypeError("handleId is required");
  checkBase64Url(envelope, "envelope");
  return native.openSleepIngressEnvelope(handleId, envelope);
}

export function drainSleepIngress(handleId: string): Promise<SleepDrainResult> {
  if (!handleId) throw new TypeError("handleId is required");
  return native.drainSleepIngress(handleId).then((raw) => JSON.parse(raw) as SleepDrainResult);
}

export function pullSleepIngressFromRelay(options: PullSleepIngressOptions): Promise<SleepRelayPullResult> {
  if (!options.handleId) throw new TypeError("handleId is required");
  checkKey(options.noiseKey, 32);
  checkHttpBaseUrl(options.baseUrl, "sleep ingress baseUrl");
  checkAccountId(options.accountId);
  checkDeviceId(options.deviceId);
  const limit = options.limit ?? 64;
  if (!Number.isInteger(limit) || limit < 1 || limit > 256) throw new RangeError("limit must be 1..256");
  const timeoutMs = checkTimeout(options.timeoutMs);
  return native.pullSleepIngressFromRelay({
    handleId: options.handleId,
    noiseKey: options.noiseKey,
    baseUrl: options.baseUrl.trim(),
    accountId: options.accountId,
    deviceId: options.deviceId,
    cursor: options.cursor ?? "",
    limit,
    autoAck: options.autoAck ?? false,
    timeoutMs,
  }).then((raw) => {
    const result = JSON.parse(raw) as SleepRelayPullResult;
    return { ...result, items: result.items.map((item) => ({ ...item, handleId: options.handleId })) };
  });
}

/** Without a handle, the legacy native ACK is used; v2 native modules reject it clearly. */
export function ackSleepIngressRelay(options: AckSleepIngressOptions): Promise<void> {
  checkKey(options.noiseKey, 32);
  checkHttpBaseUrl(options.baseUrl, "sleep ingress baseUrl");
  checkAccountId(options.accountId);
  checkDeviceId(options.deviceId);
  if (!Array.isArray(options.ackIds) || options.ackIds.length === 0 || options.ackIds.length > 256) {
    throw new RangeError("ackIds must contain 1..256 envelope ids");
  }
  for (const id of options.ackIds) {
    if (typeof id !== "string" || !VALID_ENVELOPE_ID.test(id) || id.includes("..")) {
      throw new TypeError(`invalid sleep envelope id: ${String(id)}`);
    }
  }
  const timeoutMs = checkTimeout(options.timeoutMs);
  const args = {
    noiseKey: options.noiseKey,
    baseUrl: options.baseUrl.trim(),
    accountId: options.accountId,
    deviceId: options.deviceId,
    ackIdsCsv: options.ackIds.join(","),
    timeoutMs,
  };
  if (options.handleId !== undefined) {
    if (!options.handleId) throw new TypeError("handleId is required");
    for (const id of options.ackIds) checkKey(id, 32);
    if (!native.ackSleepIngressRelayV2) throw new Error("sleep ingress ACK v2 is unavailable");
    return native.ackSleepIngressRelayV2({ ...args, handleId: options.handleId });
  }
  return native.ackSleepIngressRelay(args);
}

export function postSealedSleepEnvelope(options: PostSealedSleepEnvelopeOptions): Promise<SleepPostResult> {
  checkKey(options.noiseKey, 32);
  checkHttpBaseUrl(options.baseUrl, "sleep ingress baseUrl");
  checkAccountId(options.accountId);
  checkDeviceId(options.deviceId);
  checkBase64Url(options.envelope, "envelope");
  const timeoutMs = checkTimeout(options.timeoutMs);
  return native.postSealedSleepEnvelope({
    noiseKey: options.noiseKey,
    baseUrl: options.baseUrl.trim(),
    accountId: options.accountId,
    deviceId: options.deviceId,
    envelope: options.envelope,
    timeoutMs,
  }).then((raw) => JSON.parse(raw) as SleepPostResult);
}

export function sealSleepEnvelope(recipientPub: string, plaintext: string): Promise<string> {
  checkKey(recipientPub, 65);
  checkBase64Url(plaintext, "plaintext", true);
  return native.sealSleepEnvelope(recipientPub, plaintext);
}

export function sealSleepEnvelopeSigned(recipientPub: string, noiseKey: string, plaintext: string): Promise<string> {
  checkKey(recipientPub, 65);
  checkKey(noiseKey, 32);
  checkBase64Url(plaintext, "plaintext", true);
  return native.sealSleepEnvelopeSigned(recipientPub, noiseKey, plaintext);
}

export function stopSleepIngress(handleId: string): Promise<void> {
  if (!handleId) throw new TypeError("handleId is required");
  return native.stopSleepIngress(handleId);
}

/**
 * Sends a mobile OAuth phone admission request over Pen kind 0x04 `account-phone` and returns
 * the 6-digit SAS verification card awaiting 1-click approval on Desktop.
 * Security invariant (T6): never admits the phone as a mesh member or `accountVerified` bypass.
 */
export async function startMobileDeviceLoginNative(
  options: MobileDeviceLoginStartOptions,
): Promise<MobileDeviceLoginStartResult> {
  if (!native.startMobileDeviceLogin) {
    throw new Error("signed mobile device login requires an updated native Pen bridge");
  }
  checkKey(options.noiseKey, 32);
  const timeoutMs = checkTimeout(options.timeoutMs);
  const raw = await native.startMobileDeviceLogin({ ...options, timeoutMs });
  return JSON.parse(raw) as MobileDeviceLoginStartResult;
}

export async function pollMobileDeviceTokenNative(
  options: MobileDeviceTokenPollOptions,
): Promise<MobileDeviceTokenPollResult> {
  if (!native.pollMobileDeviceToken) {
    throw new Error("signed mobile device token poll requires an updated native Pen bridge");
  }
  checkKey(options.noiseKey, 32);
  if (!options.deviceCode.trim()) throw new TypeError("deviceCode is required");
  const timeoutMs = checkTimeout(options.timeoutMs);
  const raw = await native.pollMobileDeviceToken({ ...options, timeoutMs });
  return JSON.parse(raw) as MobileDeviceTokenPollResult;
}

export async function requestAccountPhoneAdmit(
  options: AccountPhoneAdmitOptions,
): Promise<AccountPhoneAdmitResult> {
  if (!native.requestAccountPhoneAdmit) {
    throw new Error("account phone admission requires an updated native Pen bridge");
  }
  checkKey(options.noiseKey, 32);
  checkKey(options.noisePub, 32);
  if (!options.assertionJson.trim()) {
    throw new TypeError("assertionJson is required");
  }
  const timeoutMs = checkTimeout(options.timeoutMs);
  const raw = await native.requestAccountPhoneAdmit({
    ...options,
    service: options.service || "goat2",
    timeoutMs,
  });
  return JSON.parse(raw) as AccountPhoneAdmitResult;
}

/**
 * Fetches `GET /api/account/room-key` strictly in memory over an admitted listed-client
 * Noise_IK session so the 32-byte E2EE room key never touches unencrypted cache storage.
 */
export async function fetchAccountRoomKeyNative(
  options: NodeOptions,
): Promise<AccountRoomKeyFetchResult> {
  if (!native.fetchAccountRoomKey) {
    throw new Error("in-memory room key fetch requires an updated native Pen bridge");
  }
  checkKey(options.noiseKey, 32);
  checkKey(options.noisePub, 32);
  const timeoutMs = checkTimeout(options.timeoutMs);
  const raw = await native.fetchAccountRoomKey({
    ...options,
    service: options.service || "goat2",
    timeoutMs,
  });
  return JSON.parse(raw) as AccountRoomKeyFetchResult;
}

/**
 * Queries native OS storage status for the dedicated biometric-gated Ed25519 approval signing key.
 * Never prompts for biometrics or exposes private key material to JS.
 */
export async function getApprovalSigningKeyStatus(): Promise<ApprovalSigningKeyStatus> {
  if (!native.getApprovalSigningKeyStatus) {
    return {
      provisioned: false,
      biometricAvailable: false,
      biometricProtection: "unavailable",
    };
  }
  return native.getApprovalSigningKeyStatus();
}

/**
 * Provisions a fresh dedicated Ed25519 approval signing key isolated inside native OS biometric storage
 * (iOS Keychain `.biometryCurrentSet` + CryptoKit, Android Keystore AES-256-GCM + BiometricPrompt).
 */
export async function provisionApprovalSigningKey(
  reason: string,
): Promise<ProvisionApprovalSigningKeyResult> {
  const trimmed = reason.trim();
  if (!trimmed) throw new TypeError("biometric prompt reason is required");
  if (!native.provisionApprovalSigningKey) {
    throw new Error("biometric approval key signing requires an updated native Pen bridge");
  }
  return native.provisionApprovalSigningKey(trimmed);
}

/**
 * Signs a canonical length-prefixed approval transcript inside native code after OS biometric confirmation.
 * Plaintext seed bytes are zeroed in native memory and never cross into JS.
 */
export async function signApprovalTranscript(
  transcriptBase64Url: string,
  reason: string,
): Promise<SignApprovalTranscriptResult> {
  checkBase64Url(transcriptBase64Url, "transcriptBase64Url");
  const trimmed = reason.trim();
  if (!trimmed) throw new TypeError("biometric prompt reason is required");
  if (!native.signApprovalTranscript) {
    throw new Error("biometric approval key signing requires an updated native Pen bridge");
  }
  return native.signApprovalTranscript(transcriptBase64Url, trimmed);
}

/** Deletes the dedicated biometric approval signing key (e.g. for re-pairing rotation). */
export async function resetApprovalSigningKey(): Promise<void> {
  if (!native.resetApprovalSigningKey) return;
  await native.resetApprovalSigningKey();
}
