// Full Jitter reconnect backoff (random(0, min(30_000, 300 * 2^n)), reset only after >= 30 s of healthy uptime or an
// OS network path change) lives in @goat2/client (backoff.ts), shared with the Web host transport.
export {
  RECONNECT_BASE_DELAY_MS,
  RECONNECT_HEALTHY_RESET_MS,
  RECONNECT_MAX_DELAY_MS,
  createReconnectBackoff,
  fullJitterBackoffMs,
  type ReconnectBackoffController,
} from "@goat2/client";
