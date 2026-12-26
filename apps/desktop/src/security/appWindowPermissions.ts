import type { Session } from "electron";

export type PermissionSession = Pick<
  Session,
  "setPermissionRequestHandler" | "setPermissionCheckHandler" | "setDevicePermissionHandler"
> & {
  on?: Session["on"] | undefined;
};

export interface AppWindowPermissionsOptions {
  readonly isAppUrl?: ((url: string | undefined) => boolean) | undefined;
}

type Installer = (session: PermissionSession, options?: AppWindowPermissionsOptions) => void;
let installer: Installer | null = null;

export function registerAppWindowPermissionsInstaller(next: Installer | null): void {
  installer = next;
}

export function denyCameraInAppWindows(session: PermissionSession, options?: AppWindowPermissionsOptions): void {
  if (installer !== null) return installer(session, options);
  session.setPermissionRequestHandler((_c, _p, cb) => cb(false));
  session.setPermissionCheckHandler(() => false);
  session.setDevicePermissionHandler(() => false);
}
