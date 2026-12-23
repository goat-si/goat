// Sandboxed preload of the browser's managed popups (sign-in and postcode windows). They load without the guest
// preload: a popup is another site's page, and a blank one shares its opener's world. This one restores window.prompt()
// and nothing else.
const electron = require("electron") as typeof import("electron");
(require("./syncPromptBridge.ts") as typeof import("./syncPromptBridge.ts")).installSyncPromptBridge(electron);
