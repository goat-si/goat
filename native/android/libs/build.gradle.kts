import com.android.build.gradle.LibraryExtension
import org.gradle.api.JavaVersion
import org.gradle.api.tasks.testing.Test
import org.gradle.jvm.toolchain.JavaLanguageVersion
import org.gradle.jvm.toolchain.JavaToolchainService
import org.jetbrains.kotlin.gradle.dsl.JvmTarget
import org.jetbrains.kotlin.gradle.tasks.KotlinCompile

plugins {
  id("com.android.library") version "8.9.1" apply false
  id("org.jetbrains.kotlin.android") version "2.2.21" apply false
  id("org.jetbrains.kotlin.plugin.compose") version "2.2.21" apply false
}

val goatCompileSdk = 36
val goatMinSdk = 24
val goatTargetSdk = 36
val goatNdkVersion = "27.1.12297006"

extra["compileSdkVersion"] = goatCompileSdk
extra["minSdkVersion"] = goatMinSdk
extra["targetSdkVersion"] = goatTargetSdk
extra["ndkVersion"] = goatNdkVersion

subprojects {
  group = "si.goat.mobile"
  version = "0.0.0"

  plugins.withId("com.android.library") {
    extensions.configure<LibraryExtension> {
      compileSdk = goatCompileSdk
      defaultConfig {
        minSdk = goatMinSdk
      }
      compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
      }
      testOptions {
        targetSdk = goatTargetSdk
        unitTests.isIncludeAndroidResources = true
      }
    }
  }

  tasks.withType<KotlinCompile>().configureEach {
    compilerOptions {
      jvmTarget.set(JvmTarget.JVM_17)
    }
  }

  tasks.withType<Test>().configureEach {
    val toolchains = project.extensions.getByType<JavaToolchainService>()
    javaLauncher.set(
      toolchains.launcherFor {
        languageVersion.set(JavaLanguageVersion.of(21))
      },
    )
  }
}
