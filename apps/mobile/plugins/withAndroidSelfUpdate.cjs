const fs = require("node:fs");
const path = require("node:path");
const {
  withAndroidManifest,
  withAppBuildGradle,
  withDangerousMod,
  withSettingsGradle,
} = require("expo/config-plugins");

const PLUGIN = "withAndroidSelfUpdate";
const MODULE_NAME = "goat-android-updater";
const SETTINGS_MARKER = "@generated goat-android-updater exclude";
const REQUEST_INSTALL_PERMISSION = "android.permission.REQUEST_INSTALL_PACKAGES";
const FILE_PROVIDER_CLASS = "expo.modules.goatandroidupdater.GoatApkUpdateFileProvider";
const FILE_PROVIDER_AUTHORITY = "${applicationId}.goatupdater.fileprovider";
const FILE_PATHS_RESOURCE = "@xml/goat_updater_file_paths";
const FILE_PATHS_FILENAME = "goat_updater_file_paths.xml";
const FILE_PATHS_XML = `<?xml version="1.0" encoding="utf-8"?>
<paths>
  <cache-path name="goat_apk_updates" path="goat-apk-updates/" />
</paths>
`;

const GRADLE_GUARD_BEGIN = "// @generated begin goat-android-self-update-guard";
const GRADLE_GUARD_END = "// @generated end goat-android-self-update-guard";
const GRADLE_PLAY_AAB_GUARD = [
  GRADLE_GUARD_BEGIN,
  "def goatAabTaskPattern = ~/(?i)^(?:.*:)?(?:bundle(?:Debug|Release)?|sign\\w*Bundle|package\\w*Bundle)$/",
  "def goatRequestedAabTasks = gradle.startParameter.taskNames.findAll { it ==~ goatAabTaskPattern }",
  "if (!goatRequestedAabTasks.isEmpty()) {",
  '    throw new GradleException("Play AAB bundle tasks (${goatRequestedAabTasks.join(\', \')}) must not be built with GOAT_ANDROID_SELF_UPDATE=1 (Google Play forbids REQUEST_INSTALL_PACKAGES for self-updating).")',
  "}",
  "gradle.taskGraph.whenReady { graph ->",
  "    def goatAppAabTasks = graph.allTasks.findAll { it.project.path == ':app' && it.name ==~ ~/(?i)^(?:bundle(?:Debug|Release)?|sign\\w*Bundle|package\\w*Bundle)$/ }",
  "    if (!goatAppAabTasks.isEmpty()) {",
  '        throw new GradleException("Play AAB bundle tasks (${goatAppAabTasks.collect { it.path }.join(\', \')}) must not be built with GOAT_ANDROID_SELF_UPDATE=1 (Google Play forbids REQUEST_INSTALL_PACKAGES for self-updating).")',
  "    }",
  "}",
  GRADLE_GUARD_END,
].join("\n");

function excludeFromSettingsGradle(contents) {
  // Always strip and re-insert directly before useExpoModules() so a non-clean prebuild where
  // withGoatPenRs newly inserts its overwriting assignment never lands below our additive exclude.
  const normalized = includeInSettingsGradle(contents);
  const anchor = /^([ \t]*)expoAutolinking\.useExpoModules\(\)[ \t]*$/m.exec(normalized);
  if (!anchor) {
    throw new Error(
      `${PLUGIN}: settings.gradle has no "expoAutolinking.useExpoModules()" line to add the exclude before.`,
    );
  }
  const line =
    anchor[1] +
    `expoAutolinking.exclude = ((expoAutolinking.exclude ?: []) + ['${MODULE_NAME}']).unique() // ${SETTINGS_MARKER}\n`;
  return normalized.slice(0, anchor.index) + line + normalized.slice(anchor.index);
}

function includeInSettingsGradle(contents) {
  return contents.replace(
    /^[ \t]*expoAutolinking\.exclude = \(\(expoAutolinking\.exclude \?: \[\]\) \+ \['goat-android-updater'\]\)\.unique\(\) \/\/ @generated goat-android-updater exclude\n/m,
    "",
  );
}

function applyPlayAabGuardToAppBuildGradle(contents, enabled) {
  const existing = new RegExp(
    `\\n*${GRADLE_GUARD_BEGIN.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}[\\s\\S]*?${GRADLE_GUARD_END.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\n*`,
    "g",
  );
  const stripped = contents.replace(existing, "\n").trimEnd();
  if (!enabled) return `${stripped}\n`;
  return `${stripped}\n\n${GRADLE_PLAY_AAB_GUARD}\n`;
}

function isToolsRemove(node) {
  return node?.$?.["tools:node"] === "remove";
}

function applyManifest(manifest, enabled) {
  manifest.$ ??= {};
  manifest["uses-permission"] ??= [];
  const application = manifest.application?.[0];
  if (application == null) {
    throw new Error(`${PLUGIN}: AndroidManifest.xml is missing the application element.`);
  }
  application.provider ??= [];

  if (enabled) {
    // Strip any blockedPermissions tools:node="remove" guard before adding the positive permission.
    manifest["uses-permission"] = manifest["uses-permission"].filter(
      (entry) => entry?.$?.["android:name"] !== REQUEST_INSTALL_PERMISSION,
    );
    manifest["uses-permission"].push({
      $: { "android:name": REQUEST_INSTALL_PERMISSION },
    });

    application.provider = application.provider.filter(
      (entry) => entry?.$?.["android:name"] !== FILE_PROVIDER_CLASS,
    );
    application.provider.push({
      $: {
        "android:name": FILE_PROVIDER_CLASS,
        "android:authorities": FILE_PROVIDER_AUTHORITY,
        "android:exported": "false",
        "android:grantUriPermissions": "true",
      },
      "meta-data": [
        {
          $: {
            "android:name": "android.support.FILE_PROVIDER_PATHS",
            "android:resource": FILE_PATHS_RESOURCE,
          },
        },
      ],
    });
  } else {
    // Preserve any tools:node="remove" guard (and ensure one exists) so transitive AARs cannot leak the permission.
    manifest.$["xmlns:tools"] ??= "http://schemas.android.com/tools";
    manifest["uses-permission"] = manifest["uses-permission"].filter(
      (entry) =>
        entry?.$?.["android:name"] !== REQUEST_INSTALL_PERMISSION || isToolsRemove(entry),
    );
    const hasRemoveGuard = manifest["uses-permission"].some(
      (entry) =>
        entry?.$?.["android:name"] === REQUEST_INSTALL_PERMISSION && isToolsRemove(entry),
    );
    if (!hasRemoveGuard) {
      manifest["uses-permission"].push({
        $: {
          "android:name": REQUEST_INSTALL_PERMISSION,
          "tools:node": "remove",
        },
      });
    }

    application.provider = application.provider.filter(
      (entry) => entry?.$?.["android:name"] !== FILE_PROVIDER_CLASS,
    );
  }
}

function syncFileProviderPathsXml(platformProjectRoot, enabled) {
  const xmlDir = path.join(platformProjectRoot, "app", "src", "main", "res", "xml");
  const target = path.join(xmlDir, FILE_PATHS_FILENAME);
  if (enabled) {
    fs.mkdirSync(xmlDir, { recursive: true });
    fs.writeFileSync(target, FILE_PATHS_XML);
  } else {
    fs.rmSync(target, { force: true });
  }
}

function withAndroidSelfUpdate(config, props = {}) {
  const enabled = props.enabled === true;

  config = withSettingsGradle(config, (nextConfig) => {
    const contents = nextConfig.modResults.contents;
    nextConfig.modResults.contents = enabled
      ? includeInSettingsGradle(contents)
      : excludeFromSettingsGradle(contents);
    return nextConfig;
  });

  config = withAndroidManifest(config, (nextConfig) => {
    applyManifest(nextConfig.modResults.manifest, enabled);
    return nextConfig;
  });

  config = withAppBuildGradle(config, (nextConfig) => {
    if (nextConfig.modResults.language !== "groovy") {
      throw new Error(`${PLUGIN}: expected a Groovy app/build.gradle.`);
    }
    nextConfig.modResults.contents = applyPlayAabGuardToAppBuildGradle(
      nextConfig.modResults.contents,
      enabled,
    );
    return nextConfig;
  });

  return withDangerousMod(config, [
    "android",
    (nextConfig) => {
      syncFileProviderPathsXml(nextConfig.modRequest.platformProjectRoot, enabled);
      return nextConfig;
    },
  ]);
}

module.exports = withAndroidSelfUpdate;
module.exports.MODULE_NAME = MODULE_NAME;
module.exports.REQUEST_INSTALL_PERMISSION = REQUEST_INSTALL_PERMISSION;
module.exports.FILE_PROVIDER_CLASS = FILE_PROVIDER_CLASS;
module.exports.FILE_PROVIDER_AUTHORITY = FILE_PROVIDER_AUTHORITY;
module.exports.excludeFromSettingsGradle = excludeFromSettingsGradle;
module.exports.includeInSettingsGradle = includeInSettingsGradle;
module.exports.applyPlayAabGuardToAppBuildGradle = applyPlayAabGuardToAppBuildGradle;
module.exports.applyManifest = applyManifest;
module.exports.syncFileProviderPathsXml = syncFileProviderPathsXml;
