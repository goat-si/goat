const {
  AndroidConfig,
  withAndroidManifest,
  withAppBuildGradle,
  withInfoPlist,
  withPodfile,
  withSettingsGradle,
  withXcodeProject,
} = require("expo/config-plugins");

const { MODULE_NAME, decideLink } = require("../modules/goat-pen-rs/scripts/link-state.cjs");

const PLUGIN = "withGoatPenRs";
/**
 * The link decision, written into the app for native code that runs before JS: goat-pen's startup subscriber and
 * activity package skip the Go relay preload when the Rust library is linked (it answers the list itself). Mobile Pen
 * L1-E: a Rust launch makes no Go call at startup.
 */
const INFO_PLIST_LINKED_KEY = "GoatPenRsLinked";
const MANIFEST_LINKED_KEY = "si.goat.pen.rs_linked";

/**
 * Links goat-pen-rs (the phone's Rust library: the Pen transport and services, the client core and the conversation
 * cache) into every build. Mobile Pen L3-A: the app has no Go fallback, so a build whose native artifacts do not match
 * the sources (modules/goat-pen-rs/scripts/link-state.cjs) fails the prebuild, GOAT_MOBILE_LINK_PEN_RS=0 is refused, and
 * the autolinking exclude an older prebuild wrote ("@generated goat-pen-rs exclude") is removed. Release checks also run on the app itself.
 */

/** Removes the exclude an older prebuild wrote: a prebuild without --clean must never keep it. */
function includeInPodfile(contents) {
  return contents.replace(/^([ \t]*)use_expo_modules!\(exclude: \['goat-pen-rs'\]\) # @generated goat-pen-rs exclude$/m, "$1use_expo_modules!");
}

/** The same for settings.gradle. */
function includeInSettingsGradle(contents) {
  return contents.replace(/^[ \t]*expoAutolinking\.exclude = \['goat-pen-rs'\] \/\/ @generated goat-pen-rs exclude\n/m, "");
}

/**
 * The decision for one platform, always in required mode: artifacts that are not ready throw (link-state.cjs names the
 * build command), and so do the opt-out and a decision that would leave the module out.
 */
function decide(decideFn, platform, env) {
  if ((env.GOAT_MOBILE_LINK_PEN_RS || "").trim() === "0") {
    throw new Error(
      PLUGIN + ": GOAT_MOBILE_LINK_PEN_RS=0 is not supported: every build links " + MODULE_NAME + " (the app runs Pen on " +
        "Rust only). Build its artifacts with apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh " + platform + ".",
    );
  }
  const decision = decideFn(platform, { env: { ...env, GOAT_MOBILE_REQUIRE_PEN_RS: "1" } });
  if (!decision.link) {
    throw new Error(PLUGIN + ": " + MODULE_NAME + " is required, but this " + platform + " build would leave it out: " + decision.message);
  }
  return decision;
}

/** Sets the link flag in Info.plist (the object the infoPlist mod edits). */
function setInfoPlistLinked(infoPlist, linked) {
  infoPlist[INFO_PLIST_LINKED_KEY] = linked;
  return infoPlist;
}

/** Sets the link flag as main-application meta-data in AndroidManifest.xml (the parsed manifest the mod edits). */
function setManifestLinked(manifest, linked) {
  const application = AndroidConfig.Manifest.getMainApplicationOrThrow(manifest);
  AndroidConfig.Manifest.addMetaDataItemToMainApplication(application, MANIFEST_LINKED_KEY, String(linked));
  return manifest;
}

/** props.decideLink replaces link-state.cjs's decision (tests only). */
function withGoatPenRs(config, props = {}) {
  const decideFn = props.decideLink || decideLink;
  // One decision per platform per prebuild: the autolinking exclude and the native flag always agree.
  const decisions = {};
  const decided = (platform) => (decisions[platform] ??= decide(decideFn, platform, process.env));
  config = withXcodeProject(config, (next) => {
    addReleasePhase(next.modResults);
    return next;
  });
  config = withAppBuildGradle(config, (next) => {
    next.modResults.contents = addGradleGate(next.modResults.contents);
    return next;
  });
  config = withPodfile(config, (next) => {
    decided("ios");
    next.modResults.contents = includeInPodfile(next.modResults.contents);
    return next;
  });
  config = withInfoPlist(config, (next) => {
    setInfoPlistLinked(next.modResults, decided("ios").link);
    return next;
  });
  config = withAndroidManifest(config, (next) => {
    setManifestLinked(next.modResults, decided("android").link);
    return next;
  });
  return withSettingsGradle(config, (next) => {
    decided("android");
    next.modResults.contents = includeInSettingsGradle(next.modResults.contents);
    return next;
  });
}

module.exports = withGoatPenRs;
module.exports.includeInPodfile = includeInPodfile;
module.exports.includeInSettingsGradle = includeInSettingsGradle;
module.exports.setInfoPlistLinked = setInfoPlistLinked;
module.exports.setManifestLinked = setManifestLinked;
module.exports.INFO_PLIST_LINKED_KEY = INFO_PLIST_LINKED_KEY;
module.exports.MANIFEST_LINKED_KEY = MANIFEST_LINKED_KEY;

// App-level checks also run on a project an older prebuild generated with the module excluded.
const PHASE = "Verify Rust client core";
const IOS_GATE = [
  'set -eu',
  'case "$CONFIGURATION" in *Release*|*Beta*|*TestFlight*) ;; *) exit 0 ;; esac',
  'if [ -f "$SRCROOT/.xcode.env" ]; then . "$SRCROOT/.xcode.env"; fi',
  'if [ -f "$SRCROOT/.xcode.env.local" ]; then . "$SRCROOT/.xcode.env.local"; fi',
  '"${NODE_BINARY:-node}" "$SRCROOT/../modules/goat-pen-rs/scripts/link-state.cjs" release ios',
  'if ! grep -q "^  - GoatPenRs (" "$SRCROOT/Pods/Manifest.lock"; then',
  '  echo "error: GoatClientCoreFFI.xcframework is excluded. Rerun Expo prebuild and pod install with GOAT_MOBILE_REQUIRE_CLIENT_CORE=1." >&2',
  '  exit 1',
  'fi',
].join("\n");

function addReleasePhase(project) {
  const application = project.getTarget("com.apple.product-type.application");
  if (!application) throw new Error(PLUGIN + ": no application target for " + PHASE);
  const { uuid, target: firstTarget } = application;
  if (firstTarget.buildPhases.some((phase) => phase.comment === PHASE)) return;
  const phase = project.addBuildPhase([], "PBXShellScriptBuildPhase", PHASE, uuid, {
    shellPath: "/bin/sh",
    shellScript: IOS_GATE,
  });
  project.hash.project.objects.PBXShellScriptBuildPhase[phase.uuid].alwaysOutOfDate = 1;
  const phases = firstTarget.buildPhases;
  const index = phases.findIndex((item) => item.value === phase.uuid);
  if (index < 0) throw new Error(PLUGIN + ": could not attach " + PHASE);
  phases.unshift(...phases.splice(index, 1));
}

const GRADLE_GATE = `
def verifyGoatClientCore = tasks.register("verifyGoatClientCore", Exec) {
    def linked = rootProject.findProject(":goat-pen-rs") != null
    commandLine "node", rootProject.file("../modules/goat-pen-rs/scripts/link-state.cjs"), "release", "android"
    doLast {
        if (!linked) throw new GradleException("Rust client core jniLibs excluded. Rerun Expo prebuild with GOAT_MOBILE_REQUIRE_CLIENT_CORE=1.")
    }
}
tasks.configureEach {
    if (name ==~ /(?i)pre.*(release|beta).*Build/) dependsOn(verifyGoatClientCore)
}
`;

function addGradleGate(contents) {
  return contents.includes('tasks.register("verifyGoatClientCore"') ? contents : contents + GRADLE_GATE;
}

module.exports.addReleasePhase = addReleasePhase;
module.exports.addGradleGate = addGradleGate;
