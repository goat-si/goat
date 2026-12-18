import java.util.Properties

plugins {
  id("com.android.library")
  id("org.jetbrains.kotlin.android")
}

val requiredNdkVersion = rootProject.extra["ndkVersion"] as String

fun resolveNdkDirectory(): File? {
  System.getenv("ANDROID_NDK_HOME")?.takeIf { it.isNotBlank() }?.let { path ->
    val dir = file(path)
    if (dir.isDirectory) return dir
  }
  val sdkCandidates = buildList {
    System.getenv("ANDROID_HOME")?.takeIf { it.isNotBlank() }?.let(::add)
    System.getenv("ANDROID_SDK_ROOT")?.takeIf { it.isNotBlank() }?.let(::add)
    val localProps = rootProject.file("local.properties")
    if (localProps.isFile) {
      val props = Properties().apply { localProps.inputStream().use(::load) }
      props.getProperty("ndk.dir")?.takeIf { it.isNotBlank() }?.let { ndkDir ->
        val dir = file(ndkDir)
        if (dir.isDirectory) return dir
      }
      props.getProperty("sdk.dir")?.takeIf { it.isNotBlank() }?.let(::add)
    }
  }
  return sdkCandidates
    .map { File(it, "ndk/$requiredNdkVersion") }
    .firstOrNull { it.isDirectory }
}

val hasNdk = resolveNdkDirectory() != null

android {
  namespace = "si.goat.mobile.terminal"
  ndkVersion = requiredNdkVersion

  defaultConfig {
    consumerProguardFiles("consumer-rules.pro")

    val requestedArchitectures = project.findProperty("reactNativeArchitectures") as? String
    if (!requestedArchitectures.isNullOrBlank()) {
      ndk {
        abiFilters += requestedArchitectures.split(",").map { it.trim() }.filter { it.isNotEmpty() }
      }
    }

    externalNativeBuild {
      cmake {
        cppFlags += listOf("-std=c++17", "-Wall", "-Wextra", "-Werror")
      }
    }
  }

  // Wire CMake whenever the Android NDK is available (env or local.properties). Pure JVM unit tests
  // may run without NDK, but any distributable packaging task fails loudly via verifyNativeNdkAvailable.
  if (hasNdk) {
    externalNativeBuild {
      cmake {
        path = file("src/main/cpp/CMakeLists.txt")
        version = "3.22.1"
      }
    }
  }
}

val verifyNativeNdkAvailable = tasks.register("verifyNativeNdkAvailable") {
  doLast {
    if (!hasNdk) {
      throw GradleException(
        "goat-terminal-core: Android NDK $requiredNdkVersion is required to build libgoatterminal.so " +
          "for distributable/packaging tasks. Install NDK $requiredNdkVersion under ANDROID_HOME/ndk or set " +
          "ANDROID_NDK_HOME / local.properties (sdk.dir or ndk.dir). Pure JVM unit tests (:testDebugUnitTest) " +
          "do not require the NDK.",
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
  dependsOn(verifyNativeNdkAvailable)
}

dependencies {
  testImplementation(project(":goat-platform-core"))
  testImplementation("junit:junit:4.13.2")
  testImplementation("org.robolectric:robolectric:4.16.1")
}
