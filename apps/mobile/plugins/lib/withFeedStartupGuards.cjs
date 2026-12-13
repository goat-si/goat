const { withMainApplication, withMainActivity } = require("expo/config-plugins");

// RN 0.88 loadReactNative installs its provider once. Keep every flag for the
// selected channel, changing only preallocation before Expo creates a React host.
const fabric = `
    val releaseFlags = when (DefaultNewArchitectureEntryPoint.releaseLevel) {
      ReleaseLevel.STABLE -> com.facebook.react.internal.featureflags.ReactNativeFeatureFlagsOverrides_RNOSS_Stable_Android()
      ReleaseLevel.CANARY -> com.facebook.react.internal.featureflags.ReactNativeFeatureFlagsOverrides_RNOSS_Canary_Android()
      ReleaseLevel.EXPERIMENTAL -> com.facebook.react.internal.featureflags.ReactNativeFeatureFlagsOverrides_RNOSS_Experimental_Android()
    }
    val feedFlags = object : com.facebook.react.internal.featureflags.ReactNativeFeatureFlagsProvider by releaseFlags {
      override fun disableViewPreallocationAndroid(): Boolean = true
    }
    com.facebook.react.internal.featureflags.ReactNativeFeatureFlags.dangerouslyForceOverride(feedFlags)?.let {
      android.util.Log.w("MainApplication", "RN flags accessed before startup override: " + it)
    }`;

// Expo deliberately starts with super.onCreate(null). Avoid sending the unused
// view hierarchy back to system_server over Binder when the activity stops.
const saveState = `
  override fun onSaveInstanceState(outState: Bundle) {
    super.onSaveInstanceState(outState)
    outState.clear()
  }
`;

function insert(file, anchor, body, conflict, required) {
  const { contents, language } = file;
  const index = contents.indexOf(anchor);
  if (language !== "kt" || index < 0 || !contents.includes(required)) {
    throw new Error("Feed startup guard needs the Expo Kotlin template with " + anchor);
  }
  if (contents.includes(body)) return;
  if (contents.includes(conflict)) throw new Error("Conflicting Expo startup guard for " + conflict);
  const end = index + anchor.length;
  file.contents = contents.slice(0, end) + body + contents.slice(end);
}

module.exports = function withFeedStartupGuards(config) {
  config = withMainApplication(config, (mod) => {
    insert(mod.modResults, "loadReactNative(this)", fabric, "disableViewPreallocationAndroid", "ApplicationLifecycleDispatcher.onApplicationCreate(this)");
    return mod;
  });
  return withMainActivity(config, (mod) => {
    insert(mod.modResults, "class MainActivity : ReactActivity() {", saveState, "fun onSaveInstanceState(", "super.onCreate(null)");
    return mod;
  });
};
