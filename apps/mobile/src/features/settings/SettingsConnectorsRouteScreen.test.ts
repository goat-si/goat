import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  Linking: {
    openURL: vi.fn(),
    addEventListener: vi.fn(() => ({ remove: vi.fn() })),
  },
}));

import { shouldHandleAppLink } from "../../lib/appLinking";
import { filterSettingsSections } from "./settings-search";
import { parseConnectorOAuthReturnUrl } from "./useMobileConnectors";

describe("Mobile Settings Connectors OAuth return & navigation", () => {
  it("accepts registered GOAT mobile schemes without tokens or codes", () => {
    for (const scheme of ["goat2", "goat2-dev", "goat2-preview"]) {
      const parsed = parseConnectorOAuthReturnUrl(
        `${scheme}://oauth/connector-callback?state=st_abc123&result=ok`,
      );
      expect(parsed).toEqual({ scheme, state: "st_abc123", result: "ok" });
    }
  });

  it("rejects unregistered schemes and URLs leaking raw tokens or authorization codes", () => {
    expect(
      parseConnectorOAuthReturnUrl("goat://oauth/connector-callback?state=st_1&result=ok"),
    ).toBeNull();
    expect(
      parseConnectorOAuthReturnUrl(
        "goat2://oauth/connector-callback?state=st_1&code=raw-oauth-code",
      ),
    ).toBeNull();
    expect(
      parseConnectorOAuthReturnUrl(
        "goat2://oauth/connector-callback?state=st_1&access_token=tok_secret",
      ),
    ).toBeNull();
  });

  it("filters oauth/connector-callback out of React Navigation links", () => {
    expect(
      shouldHandleAppLink("goat2://oauth/connector-callback?state=st_1&result=ok", false),
    ).toBe(false);
    expect(
      shouldHandleAppLink("goat2-dev://oauth/connector-callback?state=st_1&result=ok", true),
    ).toBe(false);
  });

  it("surfaces SettingsConnectors in settings search for gmail and standing grants", () => {
    const sections = [
      {
        title: "Automations",
        rows: [
          { id: "SettingsConnectors", target: "SettingsConnectors" as const, label: "Connectors" },
        ],
      },
    ];
    expect(filterSettingsSections(sections, "gmail")).toHaveLength(1);
    expect(filterSettingsSections(sections, "standing grants")).toHaveLength(1);
  });
});
