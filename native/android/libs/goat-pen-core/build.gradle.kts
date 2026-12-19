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
val requiredAbis =
  ((findProperty("goatPenRsAbis") ?: findProperty("reactNativeArchitectures")) as? String
    ?: "armeabi-v7a,arm64-v8a,x86,x86_64")
    .split(",")
    .map { it.trim() }
    .filter { it.isNotEmpty() }
val bindingsFile = File(bindingsDir, "expo/modules/goatpenrs/core/goat_client_core.kt")
val hasGeneratedBindings = bindingsFile.isFile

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
          "goat-pen-core: UniFFI bindings not found at $bindingsDir; compiling pure channel/resolver sources only " +
            "(JVM unit-test mode). Distributable packaging tasks require matched bindings and all ABIs.",
        )
      }
      if (jniLibsDir.isDirectory) {
        jniLibs.srcDir(jniLibsDir)
      }
    }
  }
}

val verifyGoatPenCoreNativeArtifacts = tasks.register("verifyGoatPenCoreNativeArtifacts") {
  inputs.property("requiredAbis", requiredAbis)
  doLast {
    val missing = mutableListOf<String>()
    if (!bindingsFile.isFile) {
      missing += "Kotlin UniFFI bindings (${bindingsFile.path})"
    }
    for (abi in requiredAbis) {
      val soFile = File(jniLibsDir, "$abi/libgoat2_client_ffi.so")
      if (!soFile.isFile) {
        missing += "$abi/libgoat2_client_ffi.so (${soFile.path})"
      }
    }
    if (missing.isNotEmpty()) {
      throw GradleException(
        "goat-pen-core: missing required native artifacts for packaging: ${missing.joinToString(", ")}. " +
          "Build them with apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh android (or pass " +
          "-PgoatPenRsBindingsDir=<dir> -PgoatPenRsJniLibsDir=<dir>). Pure JVM unit tests (:testDebugUnitTest) " +
          "may run without .so artifacts.",
      )
    }
  }
}

tasks.matching { task ->
  task.name in setOf(
    "assemble",
    "assembleDebug",
    "assembleRelease",
    "bundleDebugAar",
    "bundleReleaseAar",
    "mergeDebugJniLibFolders",
    "mergeReleaseJniLibFolders",
  )
}.configureEach {
  dependsOn(verifyGoatPenCoreNativeArtifacts)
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
