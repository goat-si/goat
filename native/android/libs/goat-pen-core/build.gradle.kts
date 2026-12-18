plugins {
  id("com.android.library")
  id("org.jetbrains.kotlin.android")
}

val bindingsDir =
  (findProperty("goatPenRsBindingsDir") as? String)?.let { file(it) }
    ?: file("../../../../apps/mobile/modules/goat-pen-rs/android/bindings")
val jniLibsDir =
  (findProperty("goatPenRsJniLibsDir") as? String)?.let { file(it) }
    ?: file("../../../../apps/mobile/modules/goat-pen-rs/android/src/main/jniLibs")
val hasGeneratedBindings =
  File(bindingsDir, "expo/modules/goatpenrs/core/goat_client_core.kt").isFile

android {
  namespace = "si.goat.mobile.pen"

  defaultConfig {
    consumerProguardFiles("consumer-rules.pro")
  }

  sourceSets {
    getByName("main") {
      if (hasGeneratedBindings) {
        java.srcDirs("src/main/ffi-java", bindingsDir)
      } else {
        logger.lifecycle(
          "goat-pen-core: UniFFI bindings not found at $bindingsDir; compiling pure channel/resolver sources only. " +
            "Generate bindings with apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh or pass -PgoatPenRsBindingsDir=<dir>.",
        )
      }
      if (jniLibsDir.isDirectory) {
        jniLibs.srcDir(jniLibsDir)
      }
    }
  }
}

dependencies {
  api(project(":goat-platform-core"))
  api(project(":goat-thread-feed-core"))
  // UniFFI Kotlin bindings call the Rust library through JNA (5.17.0: 16 KB-aligned libjnidispatch.so).
  implementation("net.java.dev.jna:jna:5.17.0@aar")
  implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
  testImplementation("junit:junit:4.13.2")
  testImplementation("org.robolectric:robolectric:4.16.1")
}
