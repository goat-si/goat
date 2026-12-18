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

# Compile-only annotations referenced by androidx.security:security-crypto (Tink).
-dontwarn com.google.errorprone.annotations.CanIgnoreReturnValue
-dontwarn com.google.errorprone.annotations.CheckReturnValue
-dontwarn com.google.errorprone.annotations.Immutable
-dontwarn com.google.errorprone.annotations.RestrictedApi
-dontwarn javax.annotation.Nullable
-dontwarn javax.annotation.concurrent.GuardedBy
