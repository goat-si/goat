// Ref-counted powerSaveBlocker guard lifted from GOAT v1 apps/desktop/src/cua/desktopCuaHostGuards.ts:33-99.
// Prevents display or system sleep while active runs / CUA execute, and releases automatically on window close or quit.

export type PowerSaveBlockMode = "prevent-app-suspension" | "prevent-display-sleep";

export interface PowerSaveBlockerLike {
  start(type: PowerSaveBlockMode): number;
  stop(id: number): void;
  isStarted?: (id: number) => boolean;
}

const MAX_KEY_LENGTH = 256;

export function isPowerSaveBlockMode(value: unknown): value is PowerSaveBlockMode {
  return value === "prevent-app-suspension" || value === "prevent-display-sleep";
}

export function validatePowerSaveKey(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (trimmed.length === 0 || trimmed.length > MAX_KEY_LENGTH) return null;
  return trimmed;
}

interface PowerHold {
  readonly ownerId: string;
  readonly key: string;
  readonly mode: PowerSaveBlockMode;
}

export class DesktopPowerGuard {
  readonly #blocker: PowerSaveBlockerLike | undefined;
  readonly #log: (line: string) => void;
  readonly #holds = new Map<string, PowerHold>();
  #blockerId: number | undefined;
  #activeMode: PowerSaveBlockMode | null = null;

  constructor(options: {
    readonly powerSaveBlocker?: PowerSaveBlockerLike | undefined;
    readonly log?: (line: string) => void;
  } = {}) {
    this.#blocker = options.powerSaveBlocker;
    this.#log = options.log ?? (() => {});
  }

  /** Sets or clears a ref-counted power-save block for `(ownerId, key)`. */
  set(key: string, mode: PowerSaveBlockMode | null, ownerId: string | number = "default"): void {
    const validKey = validatePowerSaveKey(key);
    if (validKey === null) return;
    const owner = String(ownerId);
    const compoundKey = `${owner}\0${validKey}`;
    if (mode === null) {
      if (!this.#holds.delete(compoundKey)) return;
    } else {
      const existing = this.#holds.get(compoundKey);
      if (existing?.mode === mode) return;
      this.#holds.set(compoundKey, { ownerId: owner, key: validKey, mode });
    }
    this.#sync();
  }

  /** Releases every hold registered by `ownerId` (e.g. when a renderer window closes or crashes). */
  releaseOwner(ownerId: string | number): void {
    const owner = String(ownerId);
    let removed = false;
    for (const [compoundKey, hold] of this.#holds) {
      if (hold.ownerId === owner) {
        this.#holds.delete(compoundKey);
        removed = true;
      }
    }
    if (removed) this.#sync();
  }

  /** Releases all holds and stops any active OS powerSaveBlocker (e.g. on app quit). */
  releaseAll(): void {
    this.#holds.clear();
    this.#stopCurrent();
  }

  activeMode(): PowerSaveBlockMode | null {
    return this.#activeMode;
  }

  activeCount(): number {
    return this.#holds.size;
  }

  isActive(): boolean {
    return this.#blockerId !== undefined && this.#activeMode !== null;
  }

  #desiredMode(): PowerSaveBlockMode | null {
    if (this.#holds.size === 0) return null;
    for (const hold of this.#holds.values()) {
      if (hold.mode === "prevent-display-sleep") return "prevent-display-sleep";
    }
    return "prevent-app-suspension";
  }

  #stopBlockerId(id: number): void {
    const blocker = this.#blocker;
    if (!blocker) return;
    try {
      if (blocker.isStarted === undefined || blocker.isStarted(id)) {
        blocker.stop(id);
      }
    } catch (error) {
      this.#log(`powerSaveBlocker stop failed: ${String(error)}`);
    }
  }

  #stopCurrent(): void {
    const id = this.#blockerId;
    this.#blockerId = undefined;
    this.#activeMode = null;
    if (id !== undefined) this.#stopBlockerId(id);
  }

  #sync(): void {
    const desired = this.#desiredMode();
    if (desired === null) {
      this.#stopCurrent();
      return;
    }
    if (desired === this.#activeMode && this.#blockerId !== undefined) {
      return;
    }
    const blocker = this.#blocker;
    if (!blocker) {
      this.#activeMode = null;
      this.#blockerId = undefined;
      return;
    }
    const previousId = this.#blockerId;
    try {
      const nextId = blocker.start(desired);
      this.#blockerId = nextId;
      this.#activeMode = desired;
      if (previousId !== undefined && previousId !== nextId) {
        this.#stopBlockerId(previousId);
      }
    } catch (error) {
      this.#log(`powerSaveBlocker start(${desired}) failed: ${String(error)}`);
      if (previousId === undefined) {
        this.#blockerId = undefined;
        this.#activeMode = null;
      }
    }
  }
}
