// The catalog's Google Workspace apps. Signing in to one goes through App Connections, wherever the person starts: that is
// where they are asked whether its content may go to their AI (GoogleConsent.tsx).
const GOOGLE_APPS: ReadonlySet<string> = new Set(["gmail", "google-calendar", "google-drive", "google-docs", "google-sheets", "google-slides"]);

export const isGoogleApp = (presetId: string): boolean => GOOGLE_APPS.has(presetId);
