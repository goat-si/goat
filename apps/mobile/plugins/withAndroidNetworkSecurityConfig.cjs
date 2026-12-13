const fs = require("node:fs");
const path = require("node:path");
const { withAndroidManifest, withDangerousMod } = require("expo/config-plugins");

// Android domain rules take hostnames, so private addresses and user-configured names need the
// compatibility defaults until those connections have a separate transport policy.
const NETWORK_SECURITY_CONFIG = `<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
  <base-config cleartextTrafficPermitted="true">
    <trust-anchors>
      <certificates src="system" />
      <certificates src="user" />
    </trust-anchors>
  </base-config>
  <domain-config cleartextTrafficPermitted="false">
    <domain includeSubdomains="true">trygoat.ai</domain>
    <domain includeSubdomains="false">158-180-76-7.sslip.io</domain>
    <domain includeSubdomains="false">goat2-pen-relay.pos090001.workers.dev</domain>
    <domain includeSubdomains="false">pen-relay.pos090001.workers.dev</domain>
    <domain includeSubdomains="false">api.axiom.co</domain>
    <domain includeSubdomains="false">u.expo.dev</domain>
    <domain includeSubdomains="false">api.github.com</domain>
    <domain includeSubdomains="false">github.com</domain>
    <domain includeSubdomains="false">objects.githubusercontent.com</domain>
    <domain includeSubdomains="false">release-assets.githubusercontent.com</domain>
    <trust-anchors>
      <certificates src="system" />
    </trust-anchors>
  </domain-config>
</network-security-config>
`;

function withNetworkSecurityConfigManifest(config) {
  return withAndroidManifest(config, (nextConfig) => {
    const application = nextConfig.modResults.manifest.application?.[0];

    if (application == null) {
      throw new Error(
        "AndroidManifest.xml is missing the application element required for network security configuration.",
      );
    }

    application.$ ??= {};
    application.$["android:networkSecurityConfig"] = "@xml/network_security_config";

    return nextConfig;
  });
}

function withNetworkSecurityConfigResource(config) {
  return withDangerousMod(config, [
    "android",
    async (config) => {
      const xmlDir = path.join(
        config.modRequest.platformProjectRoot,
        "app",
        "src",
        "main",
        "res",
        "xml",
      );
      fs.mkdirSync(xmlDir, { recursive: true });
      fs.writeFileSync(path.join(xmlDir, "network_security_config.xml"), NETWORK_SECURITY_CONFIG);
      return config;
    },
  ]);
}

module.exports = function withAndroidNetworkSecurityConfig(config) {
  return withNetworkSecurityConfigResource(withNetworkSecurityConfigManifest(config));
};
