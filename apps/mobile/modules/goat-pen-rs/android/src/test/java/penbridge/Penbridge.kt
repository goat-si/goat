package penbridge

// The gomobile AAR is compileOnly in goat-pen. Record the two JNI calls made by a token request
// so the Android unit test can check their order without loading the device library on the JVM.
object Penbridge {
  val calls = mutableListOf<String>()
  val threads = mutableListOf<Thread>()
  var file: String? = null

  @JvmStatic
  fun setDirectAddrCacheFile(path: String) {
    calls.add("file")
    threads.add(Thread.currentThread())
    file = path
  }

  @JvmStatic
  fun rustDirectDialToken(nodeId: String): String {
    calls.add("token")
    threads.add(Thread.currentThread())
    return if (file == null) "" else "generation-for-$nodeId"
  }
}
