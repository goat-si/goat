// P6-I: the Language setting switches every V1I18n (app root and V1Boundary) to the chosen catalog, and back.
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import { useGT } from "gt-react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";

import { __setClientSettingsForTests, updateClientSettings } from "../hooks/useSettings";
import { whenLocaleReady } from "../../i18n/runtime";
import { V1Boundary } from "../V1Boundary";
import { V1I18n } from "./i18n";

function Heading() {
  const gt = useGT();
  return <h1>{gt("Settings")}</h1>;
}

it("switches the lifted surfaces to the language chosen in Settings", async ({ onTestFinished }) => {
  const settings = __setClientSettingsForTests(DEFAULT_CLIENT_SETTINGS);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  onTestFinished(() => {
    root.unmount();
    host.remove();
    settings[Symbol.dispose]();
  });
  root.render(
    <V1I18n>
      <V1Boundary>
        <Heading />
      </V1Boundary>
    </V1I18n>,
  );
  const heading = () => host.querySelector("h1")?.textContent;
  await expect.poll(heading).toBe("Settings");

  await updateClientSettings({ language: "ko" });
  await whenLocaleReady();
  await expect.poll(heading).toBe("설정");
  expect(document.documentElement.lang).toBe("ko");

  await updateClientSettings({ language: "es" });
  await whenLocaleReady();
  await expect.poll(heading).toBe("Ajustes");

  await updateClientSettings({ language: "en" });
  await whenLocaleReady();
  await expect.poll(heading).toBe("Settings");
  expect(document.documentElement.lang).toBe("en");
});
