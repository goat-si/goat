pluginManagement {
  repositories {
    google()
    mavenCentral()
    gradlePluginPortal()
  }
}

dependencyResolutionManagement {
  repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
  repositories {
    google()
    mavenCentral()
  }
}

rootProject.name = "goat-android-libs"

include(
  ":goat-platform-core",
  ":goat-highlights-core",
  ":goat-thread-feed-core",
  ":goat-review-diff-core",
  ":goat-composer-editor-core",
  ":goat-bot-roster-core",
  ":goat-terminal-core",
  ":goat-pen-core",
  ":goat-agent-notifications-core",
  ":goat-android-updater-core",
  ":goat-widget-expiry-core",
)
