plugins {
  id("com.android.library")
  id("org.jetbrains.kotlin.android")
}

android {
  namespace = "si.goat.mobile.platform"
}

dependencies {
  implementation("androidx.lifecycle:lifecycle-process:2.9.3")
  implementation("androidx.core:core:1.17.0")
  implementation("androidx.activity:activity:1.8.2")
  implementation("androidx.window:window:1.5.1")
  implementation("androidx.biometric:biometric:1.1.0")
  implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
  testImplementation("junit:junit:4.13.2")
  testImplementation("org.robolectric:robolectric:4.16.1")
}
