// Safe external URL sanitization and opener shared by sign-in flows and Settings › Account.
// Kept decoupled from AccountSignInSheet.tsx so auth/onboarding callers do not pull the sheet UI into the entry bundle.
import { openExternalUrl } from "../surfaces.shell.ts";

function isLoopbackHostname(hostname: string): boolean {
  const lower = hostname.toLowerCase();
  return lower === "localhost" || lower === "127.0.0.1" || lower === "::1" || lower === "[::1]";
}

export function sanitizeExternalUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  const trimmed = url.trim();
  if (trimmed.length === 0) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "https:") return parsed.toString();
    if (parsed.protocol === "http:" && isLoopbackHostname(parsed.hostname)) return parsed.toString();
    return null;
  } catch {
    return null;
  }
}

export function openSafeExternalUrl(url: string, onOpenExternalUrl?: (url: string) => void): boolean {
  const safeUrl = sanitizeExternalUrl(url);
  if (safeUrl === null) return false;
  if (onOpenExternalUrl) {
    onOpenExternalUrl(safeUrl);
    return true;
  }
  void openExternalUrl(safeUrl).catch(() => {
    if (typeof window !== "undefined") {
      window.open(safeUrl, "_blank", "noopener,noreferrer");
    }
  });
  return true;
}
