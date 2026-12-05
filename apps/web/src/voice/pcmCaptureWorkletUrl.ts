// The worklet ships as its own same-origin build chunk: the desktop CSP allows no blob: or data: scripts
// (apps/desktop/src/electron/ElectronProtocol.ts makeDesktopContentSecurityPolicy).
import url from "./pcmCaptureWorklet.ts?worker&url";

export default url;
