plugins {
  id("com.android.library")
  id("org.jetbrains.kotlin.android")
}

android {
  namespace = "si.goat.mobile.terminal"
  ndkVersion = rootProject.extra["ndkVersion"] as String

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
  testImplementation(project(":goat-platform-core"))
  testImplementation("junit:junit:4.13.2")
  testImplementation("org.robolectric:robolectric:4.16.1")
}
