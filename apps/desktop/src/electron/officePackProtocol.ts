// Load on demand to keep Office support out of the boot bundle.
import * as Electron from "electron";
import { officePackBaseUrl, serveOfficePackAsset } from "./officePackRelay.ts";

export function relayOfficePack(request: Request, assetDirectory: string, isDevChannel: boolean): Promise<Response> {
  return serveOfficePackAsset(request, {
    assetDirectory,
    baseUrl: officePackBaseUrl(isDevChannel, process.env.GOAT2_OFFICE_PACK_BASE_URL),
    // No cookies or stored credentials: this is the app's own request, never the person's session.
    fetch: (url, init) => Electron.net.fetch(url, { ...init, credentials: "omit", cache: "no-store" }),
  });
}
