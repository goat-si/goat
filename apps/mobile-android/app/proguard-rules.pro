# GOAT 2 Native Android R8 / ProGuard rules
# Preserves JNI symbols and UniFFI JNA bindings matching apps/mobile/app.config.ts:452-456
# and apps/mobile/modules/goat-pen-rs/android/consumer-rules.pro.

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

# Native Thread Feed bridge contract & reducer DTOs shared across :goat-thread-feed-core and
# :goat-pen-core (GoatFeedReducerBridge registers with FeedReducerRegistry and projects Rust
# FeedReducerHandle commands into native FeedRow/FeedAppliedDelta/FeedViewCommands types).
-keep class si.goat.mobile.threadfeed.FeedReducerBackend { *; }
-keep class si.goat.mobile.threadfeed.FeedReducerRegistry { *; }
-keep class si.goat.mobile.threadfeed.GoatThreadFeedCoreView { *; }
-keep class si.goat.mobile.threadfeed.FeedModel { *; }
-keep class si.goat.mobile.threadfeed.FeedRow { *; }
-keep class si.goat.mobile.threadfeed.FeedKind { *; }
-keep class si.goat.mobile.threadfeed.FeedLane { *; }
-keep class si.goat.mobile.threadfeed.TextLane { *; }
-keep class si.goat.mobile.threadfeed.FeedDiff { *; }
-keep class si.goat.mobile.threadfeed.FeedRejection { *; }
-keep class si.goat.mobile.threadfeed.FeedRowPosition { *; }
-keep class si.goat.mobile.threadfeed.FeedTextLaneUpdate { *; }
-keep class si.goat.mobile.threadfeed.FeedTextLaneDelta { *; }
-keep class si.goat.mobile.threadfeed.FeedTextLaneDelta$** { *; }
-keep class si.goat.mobile.threadfeed.FeedViewCommands { *; }
-keep class si.goat.mobile.threadfeed.FeedAppliedDelta { *; }
-keep class si.goat.mobile.threadfeed.FeedBackendOutcome { *; }
-keep class si.goat.mobile.threadfeed.FeedBackendOutcome$** { *; }
-keep class si.goat.mobile.threadfeed.FeedBackendException { *; }
-keep class si.goat.mobile.threadfeed.JsonValue { *; }
-keep class si.goat.mobile.threadfeed.JsonValue$** { *; }

# RaTeX native math renderer JNI entrypoints used by goat-thread-feed-core (FeedMath.kt).
-keep class io.ratex.** { native <methods>; }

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
