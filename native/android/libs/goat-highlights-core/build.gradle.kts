plugins {
  id("com.android.library")
  id("org.jetbrains.kotlin.android")
}

android {
  namespace = "si.goat.mobile.highlights"
  ndkVersion = rootProject.extra["ndkVersion"] as String

  defaultConfig {
    consumerProguardFiles("consumer-rules.pro")

    val requestedArchitectures = project.findProperty("reactNativeArchitectures") as? String
    if (!requestedArchitectures.isNullOrBlank()) {
      ndk {
        abiFilters += requestedArchitectures.split(",").map { it.trim() }.filter { it.isNotEmpty() }
      }
    }
  }

  // Only wire CMake when the Android NDK is installed (pure JVM unit tests run without NDK).
  val hasNdk =
    System.getenv("ANDROID_NDK_HOME")?.let { file(it).isDirectory } == true ||
      System.getenv("ANDROID_HOME")?.let { file("$it/ndk/${rootProject.extra["ndkVersion"]}").isDirectory } == true ||
      System.getenv("ANDROID_SDK_ROOT")?.let { file("$it/ndk/${rootProject.extra["ndkVersion"]}").isDirectory } == true
  if (hasNdk) {
    externalNativeBuild {
      cmake {
        path = file("src/main/cpp/CMakeLists.txt")
        version = "3.22.1"
      }
    }
  }
}

dependencies {
  testImplementation("junit:junit:4.13.2")
}
