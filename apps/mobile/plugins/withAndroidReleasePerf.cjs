const withFeedStartupGuards = require("./lib/withFeedStartupGuards.cjs");
const fs = require("node:fs");
const path = require("node:path");
const { withAppBuildGradle, withDangerousMod } = require("expo/config-plugins");

const PLUGIN = "withAndroidReleasePerf";

const PROFILE_INSTALLER_BLOCK = [
  "    // Installs the APK's ART baseline profile (AndroidX libraries ship theirs, android-profiles/ adds the app's)",
  "    // at install time, so sideloaded APKs get the same ahead-of-time startup code as Play installs.",
  '    implementation("androidx.profileinstaller:profileinstaller:1.4.1")',
].join("\n");

// Expo Modules v2 references java.nio.file.Path while registering its modules. NIO only exists
// in the Android framework from API 26, so desugar these references for our API 24 minimum.
const NIO_COMPILE_OPTIONS_BLOCK = [
  "    compileOptions {",
  "        coreLibraryDesugaringEnabled true",
  "    }",
].join("\n");
const NIO_DEPENDENCY = '    coreLibraryDesugaring("com.android.tools:desugar_jdk_libs_nio:2.1.5")';

// One APK per ABI only when every build task asked for is a release APK (assemble/install of a release variant).
// Debug and dev-client builds, bundleRelease (Play splits the AAB itself), a mixed release+debug call, EAS builds (EAS
// uploads one artifact) and -PuniversalBundle stay universal.
const ABI_SPLITS_BLOCK = [
  "    splits {",
  "        abi {",
  "            def goatOutputTaskPattern = ~/(?i)(.*:)?(assemble|install|bundle)\\w*/",
  "            def goatReleaseApkTaskPattern = ~/(?i)(.*:)?(assemble|install)\\w*Release/",
  "            def goatOutputTasks = gradle.startParameter.taskNames.findAll { it ==~ goatOutputTaskPattern }",
  "            def goatReleaseApkAbiSplits = !project.hasProperty(\"universalBundle\") &&",
  "                System.getenv(\"EAS_BUILD\") != \"true\" &&",
  "                !goatOutputTasks.isEmpty() &&",
  "                goatOutputTasks.every { it ==~ goatReleaseApkTaskPattern }",
  "            enable goatReleaseApkAbiSplits",
  "            reset()",
  "            include(*((findProperty(\"reactNativeArchitectures\") ?: \"armeabi-v7a,arm64-v8a,x86,x86_64\")",
  "                .split(\",\").collect { it.trim() }.findAll { it }))",
  "            universalApk false",
  "        }",
  "    }",
].join("\n");

// AGP packages src/main/baseline-prof.txt into the APK/AAB and uses src/main/baselineProfiles/startup-prof.txt for
// the startup DEX layout of R8 release builds.
const ART_PROFILES = [
  { source: "baseline-prof.txt", target: ["app", "src", "main", "baseline-prof.txt"] },
  { source: "startup-prof.txt", target: ["app", "src", "main", "baselineProfiles", "startup-prof.txt"] },
];

function generatedBlock(tag, body) {
  return `    // @generated begin goat-release-perf-${tag}\n${body}\n    // @generated end goat-release-perf-${tag}`;
}

/** Puts body right after the top-level opener line, replacing an earlier copy of the same tagged block. */
function upsertIntoTopLevelBlock(contents, opener, tag, body) {
  const existing = new RegExp(
    `\\n    // @generated begin goat-release-perf-${tag}\\n[\\s\\S]*?\\n    // @generated end goat-release-perf-${tag}`,
  );
  const stripped = contents.replace(existing, "");
  const anchor = new RegExp(`^${opener} \\{[ \\t]*$`, "m").exec(stripped);
  if (!anchor) {
    throw new Error(`${PLUGIN}: app/build.gradle has no top-level "${opener} {" block.`);
  }
  const insertAt = anchor.index + anchor[0].length;
  return stripped.slice(0, insertAt) + "\n" + generatedBlock(tag, body) + stripped.slice(insertAt);
}

function applyReleasePerfToAppBuildGradle(contents) {
  const withSplits = upsertIntoTopLevelBlock(contents, "android", "abi-splits", ABI_SPLITS_BLOCK);
  const withCompileOptions = upsertIntoTopLevelBlock(
    withSplits, "android", "nio-compile-options", NIO_COMPILE_OPTIONS_BLOCK,
  );
  const withProfileInstaller = upsertIntoTopLevelBlock(
    withCompileOptions, "dependencies", "profileinstaller", PROFILE_INSTALLER_BLOCK,
  );
  return upsertIntoTopLevelBlock(withProfileInstaller, "dependencies", "nio-dependency", NIO_DEPENDENCY);
}

// android/ is generated (CNG, gitignored), so a copy whose source is gone is removed again.
function copyArtProfiles(projectRoot, platformProjectRoot) {
  for (const profile of ART_PROFILES) {
    const source = path.join(projectRoot, "android-profiles", profile.source);
    const target = path.join(platformProjectRoot, ...profile.target);
    if (!fs.existsSync(source)) {
      fs.rmSync(target, { force: true });
      continue;
    }
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.copyFileSync(source, target);
  }
}

function withAndroidReleasePerf(config) {
  config = withFeedStartupGuards(config);
  config = withAppBuildGradle(config, (nextConfig) => {
    if (nextConfig.modResults.language !== "groovy") {
      throw new Error(`${PLUGIN}: expected a Groovy app/build.gradle.`);
    }
    nextConfig.modResults.contents = applyReleasePerfToAppBuildGradle(nextConfig.modResults.contents);
    return nextConfig;
  });
  return withDangerousMod(config, [
    "android",
    (nextConfig) => {
      copyArtProfiles(nextConfig.modRequest.projectRoot, nextConfig.modRequest.platformProjectRoot);
      return nextConfig;
    },
  ]);
}

module.exports = withAndroidReleasePerf;
module.exports.applyReleasePerfToAppBuildGradle = applyReleasePerfToAppBuildGradle;
module.exports.copyArtProfiles = copyArtProfiles;
