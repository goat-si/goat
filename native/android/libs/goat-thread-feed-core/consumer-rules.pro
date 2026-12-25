# RaTeX draws formulas through JNI (FeedMath.kt): its library finds these methods by name.
-keep class io.ratex.** { native <methods>; }
# Pages in a feed web view call these methods by name (FeedWebViewPool.kt).
-keepattributes RuntimeVisibleAnnotations
-keepclassmembers class si.goat.mobile.threadfeed.** {
  @android.webkit.JavascriptInterface <methods>;
}
