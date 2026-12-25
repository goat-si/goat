# GOAT 2 Native Android R8 / ProGuard rules
# Rules of the app itself. Each module in native/android/libs brings its own in consumer-rules.pro.

-dontwarn kotlin.MustUseReturnValues
-dontwarn java.awt.**

# WorkManager InputMerger reflection constructors (used by widgets & background sync).
-keep class * extends androidx.work.InputMerger { <init>(); }

# Native C/C++ JNI entrypoints (goat-terminal & goat-highlights).
# Native .so targets must be linked with -Wl,-z,max-page-size=16384 for Android 15+ 16 KB pages.
-keep class expo.modules.goatterminal.GhosttyBridge { native <methods>; }
-keep class expo.modules.goathighlights.HighlightsNative { native <methods>; }

# UniFFI Kotlin bindings resolve Rust symbols dynamically through JNA at runtime.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class expo.modules.goatpenrs.core.** { *; }

# Preserve runtime annotations and WebView @JavascriptInterface bridge classes/methods
# (FeedWebViewPool anonymous bridge, McpAppJsRelay, LiveVisualJsBridge).
-keepattributes *Annotation*
-keepclasseswithmembers class * {
    @android.webkit.JavascriptInterface <methods>;
}

# Reflective native bridge entrypoints resolved via Class.forName(...) at runtime.
-keep class si.goat.mobile.platform.NativeSuspension { *; }
-keep class si.goat.mobile.platform.NativeSuspension$Companion { *; }
-keep class expo.modules.goatterminal.GhosttyTerminalNativeBridge { *; }

# Compile-only annotations referenced by androidx.security:security-crypto (Tink).
-dontwarn com.google.errorprone.annotations.CanIgnoreReturnValue
-dontwarn com.google.errorprone.annotations.CheckReturnValue
-dontwarn com.google.errorprone.annotations.Immutable
-dontwarn com.google.errorprone.annotations.RestrictedApi
-dontwarn javax.annotation.Nullable
-dontwarn javax.annotation.concurrent.GuardedBy
