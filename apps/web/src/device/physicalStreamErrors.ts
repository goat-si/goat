/** Why the host holds the picture of a physical iPhone or iPad back. Each ends by itself or by the person's hand. */
export type DeviceCurtain = "privacy" | "lock_unknown" | "locked" | "paused";

export type PhysicalStreamReaction =
  /** Live video may come back at once: a few quick attempts, then snapshots. */
  | { readonly kind: "retry" }
  /** `live`: whether live video keeps trying behind the snapshots. */
  | { readonly kind: "snapshots"; readonly live: boolean }
  | { readonly kind: "curtain"; readonly curtain: DeviceCurtain }
  /** The person has to do something first. */
  | { readonly kind: "error" };

const RETRY: PhysicalStreamReaction = { kind: "retry" };
const ERROR: PhysicalStreamReaction = { kind: "error" };
const NO_LIVE_VIDEO: PhysicalStreamReaction = { kind: "snapshots", live: false };

const REACTIONS: ReadonlyMap<string, PhysicalStreamReaction> = new Map<string, PhysicalStreamReaction>([
  ["video_stream_stopped", RETRY],
  ["stream_stalled", RETRY],
  ["sidecar_unavailable", RETRY],
  ["timeout", RETRY],
  ["device_busy", RETRY],
  ["upstream_error", RETRY],
  ["wifi_unavailable", RETRY],
  ["video_stream_unavailable", NO_LIVE_VIDEO],
  ["unsupported_ios_version", NO_LIVE_VIDEO],
  ["privacy_curtain_active", { kind: "curtain", curtain: "privacy" }],
  ["lock_state_unknown", { kind: "curtain", curtain: "lock_unknown" }],
  ["device_locked", { kind: "curtain", curtain: "locked" }],
  ["device_paused", { kind: "curtain", curtain: "paused" }],
  ["sensor_conflict_9022", ERROR],
  ["pairing_required", ERROR],
  ["developer_mode_disabled", ERROR],
  ["not_found", ERROR],
  ["device_not_found", ERROR],
  ["unauthorized", ERROR],
  ["forbidden", ERROR],
  ["operator_only", ERROR],
  ["remote_vpn_blocked", ERROR],
  ["invalid_input", ERROR],
]);

/** How the panel reacts to an error code of the video stream or the screenshot route. An unknown code is not fatal. */
export function physicalStreamReaction(code: string): PhysicalStreamReaction {
  return REACTIONS.get(code) ?? { kind: "snapshots", live: true };
}
