const { WarningAggregator, withPodfile, withSettingsGradle } = require("expo/config-plugins");

const { MODULE_NAME, decideLink } = require("../modules/goat-pen-rs/scripts/link-state.cjs");

const PLUGIN = "withGoatPenRs";
const MARKER = "@generated goat-pen-rs exclude";

/**
 * Links goat-pen-rs (the phone's Rust library: the Rust client core and the conversation cache) only into builds whose
 * native artifacts match the sources (modules/goat-pen-rs/scripts/link-state.cjs). Otherwise Expo autolinking leaves
 * the module out and the app runs as it did before goat-pen-rs was linked; GOAT_MOBILE_REQUIRE_PEN_RS=1 (or
 * GOAT_MOBILE_LINK_PEN_RS=1) makes that a prebuild error instead, GOAT_MOBILE_LINK_PEN_RS=0 always leaves it out.
 */
function excludeFromPodfile(contents) {
  if (contents.includes(MARKER)) return contents;
  const anchor = /^([ \t]*)use_expo_modules!([ \t]*)$/m.exec(contents);
  if (!anchor) throw new Error(PLUGIN + ": the Podfile has no bare \"use_expo_modules!\" line to add the exclude to.");
  const replacement = anchor[1] + "use_expo_modules!(exclude: ['" + MODULE_NAME + "']) # " + MARKER;
  return contents.slice(0, anchor.index) + replacement + contents.slice(anchor.index + anchor[0].length);
}

function excludeFromSettingsGradle(contents) {
  if (contents.includes(MARKER)) return contents;
  const anchor = /^([ \t]*)expoAutolinking\.useExpoModules\(\)[ \t]*$/m.exec(contents);
  if (!anchor) {
    throw new Error(PLUGIN + ": settings.gradle has no \"expoAutolinking.useExpoModules()\" line to add the exclude before.");
  }
  const line = anchor[1] + "expoAutolinking.exclude = ['" + MODULE_NAME + "'] // " + MARKER + "\n";
  return contents.slice(0, anchor.index) + line + contents.slice(anchor.index);
}

/** Undoes excludeFromPodfile: a prebuild without --clean that now links must not keep an earlier exclude. */
function includeInPodfile(contents) {
  return contents.replace(/^([ \t]*)use_expo_modules!\(exclude: \['goat-pen-rs'\]\) # @generated goat-pen-rs exclude$/m, "$1use_expo_modules!");
}

/** Undoes excludeFromSettingsGradle. */
function includeInSettingsGradle(contents) {
  return contents.replace(/^[ \t]*expoAutolinking\.exclude = \['goat-pen-rs'\] \/\/ @generated goat-pen-rs exclude\n/m, "");
}

/** The decision for one platform; throws in strict mode, warns when auto mode leaves the module out. */
function decide(decideFn, platform, env) {
  const decision = decideFn(platform, { env });
  if (!decision.link) {
    if (platform === "ios") WarningAggregator.addWarningIOS(PLUGIN, decision.message);
    else WarningAggregator.addWarningAndroid(PLUGIN, decision.message);
  }
  return decision;
}

/** props.decideLink replaces link-state.cjs's decision (tests only). */
function withGoatPenRs(config, props = {}) {
  const decideFn = props.decideLink || decideLink;
  config = withPodfile(config, (next) => {
    const contents = next.modResults.contents;
    next.modResults.contents = decide(decideFn, "ios", process.env).link ? includeInPodfile(contents) : excludeFromPodfile(contents);
    return next;
  });
  return withSettingsGradle(config, (next) => {
    const contents = next.modResults.contents;
    next.modResults.contents = decide(decideFn, "android", process.env).link
      ? includeInSettingsGradle(contents)
      : excludeFromSettingsGradle(contents);
    return next;
  });
}

module.exports = withGoatPenRs;
module.exports.excludeFromPodfile = excludeFromPodfile;
module.exports.excludeFromSettingsGradle = excludeFromSettingsGradle;
module.exports.includeInPodfile = includeInPodfile;
module.exports.includeInSettingsGradle = includeInSettingsGradle;
