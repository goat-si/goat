# UniFFI Kotlin bindings bind native functions by name through JNA at run time: R8 must keep both.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class expo.modules.goatpenrs.core.** { *; }
-dontwarn java.awt.**
