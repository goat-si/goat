import * as NodeAssert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeModule from "node:module";
import * as NodeURL from "node:url";
import { test } from "vitest";

const require = NodeModule.createRequire(import.meta.url);
const __dirname = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const { XML } = require("expo/config-plugins");

test("Android requires system-trusted HTTPS for shipped public services and keeps private host compatibility", async () => {
  const appConfig = NodeFS.readFileSync(NodePath.join(__dirname, "../app.config.ts"), "utf8");
  const pluginPath = appConfig.match(
    /\.\/plugins\/withAndroid(?:CleartextTraffic|NetworkSecurityConfig)\.cjs/,
  )?.[0];
  NodeAssert.ok(pluginPath, "Android network plugin must be registered");
  const plugin = require(NodePath.join(__dirname, "..", pluginPath));
  const config = plugin({ name: "test", slug: "test" });
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat-android-network-"));
  try {
    const modRequest = { platformProjectRoot: root };
    const manifest = await config.mods.android.manifest({
      modRequest,
      modResults: { manifest: { application: [{ $: {} }] } },
    });
    NodeAssert.equal(
      manifest.modResults.manifest.application[0].$["android:networkSecurityConfig"],
      "@xml/network_security_config",
    );
    await config.mods.android.dangerous({ modRequest });
    const configFile = await XML.parseXMLAsync(
      NodeFS.readFileSync(
        NodePath.join(root, "app/src/main/res/xml/network_security_config.xml"),
        "utf8",
      ),
    );
    const policy = configFile["network-security-config"];
    const [defaultPolicy] = policy["base-config"];
    NodeAssert.equal(defaultPolicy.$.cleartextTrafficPermitted, "true");
    NodeAssert.deepEqual(
      defaultPolicy["trust-anchors"][0].certificates.map(({ $ }) => $.src),
      ["system", "user"],
    );

    const [publicServicePolicy] = policy["domain-config"] ?? [];
    NodeAssert.ok(publicServicePolicy, "shipped public services need a stricter Android policy");
    NodeAssert.equal(publicServicePolicy.$.cleartextTrafficPermitted, "false");
    NodeAssert.deepEqual(
      publicServicePolicy["trust-anchors"][0].certificates.map(({ $ }) => $.src),
      ["system"],
    );
    const releaseRelayDomains = NodeFS.readFileSync(
      NodePath.join(__dirname, "../../../pen/internal/relays/release.txt"),
      "utf8",
    )
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line.length > 0 && !line.startsWith("#"))
      .map((url) => new URL(url).hostname);
    NodeAssert.deepEqual(publicServicePolicy.domain, [
      { _: "trygoat.ai", $: { includeSubdomains: "true" } },
      ...releaseRelayDomains,
      "api.axiom.co",
      "u.expo.dev",
    ]);
  } finally {
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
});
