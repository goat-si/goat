const { withMainActivity } = require("expo/config-plugins");

// On Android API <= 29, returning WindowInsetsCompat.CONSUMED from any child or sibling view
// stops inset dispatch to subsequent siblings unless ViewGroupCompat.installCompatInsetsDispatch
// is installed on the window root. ComposeView + RN SafeAreaProvider coexist on minSdk 24.
const COMPAT_INSETS_DISPATCH_CALL = `
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
      ViewGroupCompat.installCompatInsetsDispatch(window.decorView)
    }`;

function insertAfter(contents, anchor, insertion, description) {
  const index = contents.indexOf(anchor);
  if (index === -1) {
    throw new Error(
      `withAndroidCompatInsetsDispatch: could not find ${description} in MainActivity — the Expo template changed; update the plugin anchors.`,
    );
  }
  const end = index + anchor.length;
  return contents.slice(0, end) + insertion + contents.slice(end);
}

function addImport(contents, importLine) {
  if (contents.includes(importLine)) {
    return contents;
  }
  return insertAfter(
    contents,
    "import android.os.Bundle",
    `\n${importLine}`,
    "the android.os.Bundle import",
  );
}

module.exports = function withAndroidCompatInsetsDispatch(config) {
  return withMainActivity(config, (nextConfig) => {
    let contents = nextConfig.modResults.contents;
    if (nextConfig.modResults.language !== "kt") {
      throw new Error("withAndroidCompatInsetsDispatch: MainActivity must be Kotlin.");
    }
    if (contents.includes("ViewGroupCompat.installCompatInsetsDispatch")) {
      return nextConfig;
    }

    contents = addImport(contents, "import android.os.Build");
    contents = addImport(contents, "import androidx.core.view.ViewGroupCompat");
    contents = insertAfter(
      contents,
      "super.onCreate(null)",
      COMPAT_INSETS_DISPATCH_CALL,
      "the super.onCreate call",
    );

    nextConfig.modResults.contents = contents;
    return nextConfig;
  });
};
