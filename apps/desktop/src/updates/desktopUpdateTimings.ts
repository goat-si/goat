import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";

export class UpdateCheckTimeout extends UpdateDiagnostic { constructor() { super("updateServerTimeout"); } }
export const STARTUP_DELAY = 15_000;
export const POLL_INTERVAL = 4 * 60 * 60_000;
export const DEFAULT_IDLE_INSTALL_DELAY_MS = 60_000;
export const DEFAULT_AWAY_RECHECK_MS = 60_000;
export const DEFAULT_RESTART_STALL_TIMEOUT_MS = 15_000;
export const DOWNLOAD_PROGRESS_THROTTLE_MS = 100;
