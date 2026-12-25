// Vitest global setup of the browser project: runs before it starts Chromium, and not for the unit projects.
import { requireTestBrowserOnStartupDisk } from "./testBrowserDisk.ts";

export default requireTestBrowserOnStartupDisk;
