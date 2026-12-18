// Process-wide Pen path signals on the Rust side (mobile Pen L2-E). After a network path change every Rust dialer
// forgets its relay winners and the resolved MagicDNS names go (Go ForgetRelayWinners); after a transport change or a
// return from the background no open Rust relay tunnel takes a new session (Go RetireTunnels). Both are process-wide
// GoatPenRs functions: reading them creates no transport or service. A binary without them (older than L2-E, or without
// GoatPenRs) skips them.
import { loadExpo } from "../native/lazyNativeModules";

export interface RustPenPathsNative {
  readonly penForgetPaths?: () => void;
  readonly penRetireTunnels?: () => number;
}

let override: { readonly native: RustPenPathsNative | null } | null = null;

async function pathsNative(): Promise<RustPenPathsNative | null> {
  if (override) return override.native;
  const { requireOptionalNativeModule } = await loadExpo();
  return requireOptionalNativeModule<RustPenPathsNative>("GoatPenRs") ?? null;
}

/** Forgets every Rust relay winner and MagicDNS answer of this process; resolves even when the binary has none. */
export async function forgetRustPenPaths(): Promise<void> {
  try {
    const native = await pathsNative();
    if (typeof native?.penForgetPaths === "function") native.penForgetPaths();
  } catch {
    // A native call that fails changes nothing: the next dial still races every path.
  }
}

/** Retires every Rust relay tunnel of this process; resolves even when the binary has none. */
export async function retireRustPenTunnels(): Promise<void> {
  try {
    const native = await pathsNative();
    if (typeof native?.penRetireTunnels === "function") native.penRetireTunnels();
  } catch {
    // As above: a tunnel that is not retired goes stale after its silence bound and takes no new session then.
  }
}

/** What a network path change reaches (mobile Pen L3-A: Rust only). */
export interface PenPathForgetters {
  /** The Rust direct-hint store when this launch claimed it (its network change also forgets every Rust path). */
  readonly rustHints: { directHintsNetworkChanged(): Promise<void> } | null;
  /** The Rust socket adapter (its forget also forgets every Rust path). */
  readonly rustSocketAdapter: () => Promise<{ forgetRelayWinners(): Promise<void> } | null>;
}

/**
 * After a network path change every Rust dialer forgets its relay winners and MagicDNS answers once, through the hint
 * store, else the Rust socket adapter, else directly (a launch with Rust HTTP alone). A failing call changes nothing.
 */
export async function forgetPenPathsEverywhere(f: PenPathForgetters): Promise<void> {
  try {
    if (f.rustHints) return await f.rustHints.directHintsNetworkChanged();
    const adapter = await f.rustSocketAdapter().catch(() => null);
    if (adapter !== null) return await adapter.forgetRelayWinners();
    return await forgetRustPenPaths();
  } catch {
    // The next dial still races every path.
  }
}

export function setRustPenPathsNativeForTests(native: RustPenPathsNative | null | undefined): void {
  override = native === undefined ? null : { native };
}
