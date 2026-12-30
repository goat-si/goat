package si.goat.mobile.core.ffi

/**
 * For a build without the Rust library, such as the compile check of a pull request. The rules of the list are only in Rust, so there is no list
 * here. verifyGoatNativeFfiArtifacts keeps this out of a release.
 */
internal object DirectThreadListPartitionUniFfi : ThreadListPartitionFfi {
    override fun partition(input: RustListInput): RustListLayout = missing()
    override fun threadIdsHiddenByBots(threads: List<RustListThread>, bots: List<RustListBot>, showBotThreads: Boolean, nowMs: Long): Set<String> = missing()
    override fun runningBotThreadIds(threads: List<RustListThread>, nowMs: Long): List<String> = missing()
    override fun noteBotsFold(current: List<RustBotsFoldHold>, runningIds: List<String>, nowMs: Long, holdMs: Long): List<RustBotsFoldHold> = missing()

    private fun missing(): Nothing = error(
        "The Threads list needs the Rust library. Run native/goat-pen-rs/scripts/build-host-test-ffi.sh, then source " +
            "target/goat-pen-rs/host-jvm/gradle.env before ./gradlew.",
    )
}
