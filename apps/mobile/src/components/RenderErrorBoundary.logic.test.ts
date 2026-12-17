import { expect, it } from "vite-plus/test";

import { errorDetailsLocation, errorDetailsPreview } from "./RenderErrorBoundary.logic";

it("previews the first line up to 300 units without splitting an emoji", () => {
  expect(errorDetailsPreview(`${"a".repeat(299)}😀 more`)).toBe("a".repeat(299));
  expect(errorDetailsPreview(`${"a".repeat(298)}😀 more`)).toBe(`${"a".repeat(298)}😀`);
  expect(errorDetailsPreview("TypeError: boom 🚀\n    at render")).toBe("TypeError: boom 🚀");
});

it("names where a Hermes release error was thrown and the component that rendered it", () => {
  const details = [
    "TypeError: Object is not a function",
    "    at anonymous (address at main.jsbundle:1:812345)",
    "    at useSettingsRows (address at main.jsbundle:1:812100)",
    "    at LocalSettingsRouteScreen (address at main.jsbundle:1:811900)",
    "Component stack:",
    "",
    "    at LocalSettingsRouteScreen (address at main.jsbundle:1:811900)",
    "    at SettingsRouteScreen (address at main.jsbundle:1:811000)",
  ].join("\n");
  expect(errorDetailsLocation(details)).toBe("at useSettingsRows\nin LocalSettingsRouteScreen");
});

it("reads the older 'in Component' stack form and leaves out what it cannot find", () => {
  expect(errorDetailsLocation("TypeError: boom\nComponent stack:\n    in SettingsList\n    in View")).toBe(
    "in SettingsList",
  );
  expect(errorDetailsLocation("TypeError: boom\n    at render (file.tsx:4:2)")).toBe("at render");
  expect(errorDetailsLocation("Unknown render error")).toBe("");
});

it("names only real stack frames: no paths, URLs, prose or native trampolines", () => {
  expect(errorDetailsLocation("TypeError: boom\n    at brokenScreen.tsx:42")).toBe("");
  expect(errorDetailsLocation("TypeError: boom\n    at file:///app/main.jsbundle:1:123")).toBe("");
  expect(errorDetailsLocation("TypeError: boom\nComponent stack:\nin this case the row broke\n    in SettingsRow")).toBe(
    "in SettingsRow",
  );
  expect(
    errorDetailsLocation(
      "TypeError: Object is not a function\n    at map (native)\n    at forEach (native)\n    at buildRows (address at main.jsbundle:1:42)",
    ),
  ).toBe("at buildRows");
});
