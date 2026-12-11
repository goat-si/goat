import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, it } from "vite-plus/test";

it("schedules widget expiry on a serial executor and drains it on destroy", () => {
  const source = readFileSync(fileURLToPath(new URL("./android/src/main/java/expo/modules/goatwidgetexpiry/GoatWidgetExpiryModule.kt", import.meta.url)), "utf8");
  expect(source).toMatch(/Executors\.newSingleThreadExecutor\(\)/);
  expect(source).toMatch(/executor\.execute\s*\{\s*WidgetExpiryReceiver\.schedule\(/);
  expect(source).toMatch(/OnDestroy\s*\{\s*executor\.shutdown\(\)/);
});
