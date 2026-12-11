const themeVariables = require("../generated-uniwind-default-theme-variables.json");
const {
  AndroidConfig,
  withAndroidColors,
  withAndroidColorsNight,
  withAndroidStyles,
} = require("expo/config-plugins");

const WINDOW_BACKGROUND_COLORS = {
  light: themeVariables.light["--color-screen"],
  night: themeVariables.dark["--color-screen"],
};

function assignStyleItem(style, name, value, extraAttrs) {
  style.item = style.item ?? [];
  const existing = style.item.find((item) => item.$?.name === name);
  if (existing) {
    existing._ = value;
    if (extraAttrs) {
      existing.$ = { ...existing.$, ...extraAttrs };
    }
  } else {
    style.item.push({ _: value, $: { name, ...extraAttrs } });
  }
}

function withEdgeToEdgeThemeStyles(config) {
  return withAndroidStyles(config, (nextConfig) => {
    const resources = nextConfig.modResults.resources;
    resources.$ = {
      ...(resources.$ ?? {}),
      "xmlns:tools": "http://schemas.android.com/tools",
    };
    resources.style = resources.style ?? [];

    const appTheme = resources.style.find((style) => style.$?.name === "AppTheme");
    if (!appTheme) {
      throw new Error("withAndroidEdgeToEdgeTheme: AppTheme is missing from styles.xml.");
    }

    // Match GOAT 2's screen background before React paints and disable Android 10-15's
    // forced translucent scrims over our transparent edge-to-edge system bars.
    assignStyleItem(appTheme, "android:windowBackground", "@color/app_window_background");
    assignStyleItem(appTheme, "android:enforceNavigationBarContrast", "false", {
      "tools:targetApi": "q",
    });
    assignStyleItem(appTheme, "android:enforceStatusBarContrast", "false", {
      "tools:targetApi": "q",
    });
    assignStyleItem(appTheme, "android:windowLayoutInDisplayCutoutMode", "shortEdges", {
      "tools:targetApi": "p",
    });

    return nextConfig;
  });
}

function withEdgeToEdgeWindowColors(config) {
  config = withAndroidColors(config, (nextConfig) => {
    nextConfig.modResults = AndroidConfig.Colors.assignColorValue(nextConfig.modResults, {
      name: "app_window_background",
      value: WINDOW_BACKGROUND_COLORS.light,
    });
    return nextConfig;
  });
  config = withAndroidColorsNight(config, (nextConfig) => {
    nextConfig.modResults = AndroidConfig.Colors.assignColorValue(nextConfig.modResults, {
      name: "app_window_background",
      value: WINDOW_BACKGROUND_COLORS.night,
    });
    return nextConfig;
  });
  return config;
}

module.exports = function withAndroidEdgeToEdgeTheme(config) {
  return withEdgeToEdgeWindowColors(withEdgeToEdgeThemeStyles(config));
};
