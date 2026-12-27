// The catalog's Google Workspace apps. Signing in to one goes through App Connections, wherever the person starts: that is
// where they are asked whether its content may go to their AI (GoogleConsent.tsx). A server added by hand under another
// name is known by its address.
const GOOGLE_APPS: Readonly<Record<string, string>> = {
  "gmailmcp.googleapis.com": "gmail",
  "calendarmcp.googleapis.com": "google-calendar",
  "drivemcp.googleapis.com": "google-drive",
  "docsmcp.googleapis.com": "google-docs",
  "sheetsmcp.googleapis.com": "google-sheets",
  "slidesmcp.googleapis.com": "google-slides",
};

/** The catalog id of the Google app this is, by its own id or its address. Null: not a Google app. */
export function googleAppOf(id: string, url: string | null | undefined): string | null {
  if (Object.values(GOOGLE_APPS).includes(id)) return id;
  try {
    const host = url ? new URL(url).hostname : "";
    return Object.hasOwn(GOOGLE_APPS, host) ? GOOGLE_APPS[host] ?? null : null;
  } catch {
    return null;
  }
}
