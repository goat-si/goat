// GOAT 2 Desktop preload installs window.goat2Desktop; v1 preload installed window.desktopBridge.
export function isElectronRenderer(): boolean {
  return (
    typeof window !== "undefined" &&
    (window.goat2Desktop !== undefined || window.desktopBridge !== undefined)
  );
}

// Preload installs the desktop bridge before web code runs, so module-load detection is reliable.
export const isElectron = isElectronRenderer();
