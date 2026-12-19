// The TypeScript contracts of the phone's Pen surfaces (options, results, events, the socket transport shape the Rust
// adapter implements), as the Go-linked package declared them. Mobile Pen L3-A moved them here and L3-B deleted that
// package; types only, nothing here runs.

export type SocketPurpose = "machine" | "pairing";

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
export interface SocketOptions extends NodeOptions {
  path: string;
  purpose?: SocketPurpose;
  racer?: boolean;
  /** The environment this socket serves; the Rust adapter scopes the native frame batcher by it (penActiveScope.ts). */
  environmentId?: string;
}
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
export interface UploadProgressEvent {
  requestId: string;
  bytesSent: number;
  totalBytes: number;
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

export interface PairResult {
  pairingId: string;
  code: string;
  sas: string;
  handshakeHash: string;
}

/** The socket transport calls PenSocket and platform.ts make (the Rust adapter in penTransportBridge.ts implements them). */
export interface PenSocketModule {
  openSocket(options: SocketOptions): Promise<string>;
  cancelOpen(requestId: string): Promise<void>;
  sendText(id: string, text: string): Promise<void>;
  closeSocket(id: string, code: number, reason: string): Promise<void>;
  socketPath(id: string): Promise<SocketPathKind>;
  forgetDirectAddrs(nodeId: string): Promise<void>;
  clearDirectAddrs(): Promise<void>;
  forgetRelayWinners(): Promise<void>;
  forgetNodeRelayWinner(nodeId: string): Promise<void>;
  onSocketMessage(id: string, listener: (event: SocketMessage) => void): Subscription;
  onSocketClose(id: string, listener: (event: SocketClose) => void): Subscription;
  onTransportActivity(id: string, listener: (event: TransportActivity) => void): Subscription;
}

/** The pairing calls createPenPairing makes (penPairing.ts), served by penPairingServices.ts on Rust. */
export interface PenPairingModule {
  pair(options: PairOptions): Promise<PairResult>;
  pairRequest(id: string, method: "GET" | "POST", path: string, body: string, timeoutMs: number): Promise<{ status: number; body: string }>;
  closePairing(id: string): Promise<void>;
  openSocket(options: SocketOptions): Promise<string>;
  closeSocket(id: string, code: number, reason: string): Promise<void>;
}
