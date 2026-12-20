package si.goat.mobile.ui.features.library

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.features.library.BotNotes
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.MemoryDocument
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.features.library.memory.MemoryController
import si.goat.mobile.features.library.memory.MemoryReader

@OptIn(ExperimentalCoroutinesApi::class)
class MemoryControllerTest {
    @Test fun reconnectOnlyReadsAgainIfFreshListAuthorizesFile() = runTest {
        val file = MemoryFile("folder/private.md", 1)
        val client = object : GoatMemoryClient {
            var present = true
            var reads = 0
            override suspend fun memoryStatus(environmentId: String): MemoryStatus? = null
            override suspend fun memoryListFiles(environmentId: String) = if (present) listOf(file) else emptyList()
            override suspend fun memoryReadFile(environmentId: String, path: String): MemoryDocument { reads++; return MemoryDocument(path, "secret", 1) }
            override suspend fun listBotNotes(environmentId: String) = BotNotes(emptyList())
        }
        val controller = MemoryController(client, "m", this)
        controller.load(); runCurrent(); controller.open(file); runCurrent()
        assertTrue(controller.reader is MemoryReader.Ready)
        client.present = false
        controller.load(); runCurrent()
        assertEquals(MemoryReader.Closed, controller.reader)
        assertEquals(1, client.reads)
    }

    @Test fun closingReaderCancelsPendingRead() = runTest {
        val file = MemoryFile("file.md", 1)
        val wait = CompletableDeferred<MemoryDocument>()
        val client = object : GoatMemoryClient {
            override suspend fun memoryStatus(environmentId: String): MemoryStatus? = null
            override suspend fun memoryListFiles(environmentId: String) = listOf(file)
            override suspend fun memoryReadFile(environmentId: String, path: String) = wait.await()
            override suspend fun listBotNotes(environmentId: String) = BotNotes(emptyList())
        }
        val controller = MemoryController(client, "m", this)
        controller.open(file); runCurrent(); controller.closeReader()
        wait.complete(MemoryDocument(file.path, "late", 1)); runCurrent()
        assertEquals(MemoryReader.Closed, controller.reader)
    }
    @Test fun refreshingDoesNotReplaceAFileOpenedWhileTheListIsLoading() = runTest {
        val first = MemoryFile("first.md", 1)
        val second = MemoryFile("second.md", 1)
        val pendingList = CompletableDeferred<List<MemoryFile>>()
        val client = object : GoatMemoryClient {
            var delayList = false
            override suspend fun memoryStatus(environmentId: String): MemoryStatus? = null
            override suspend fun memoryListFiles(environmentId: String) = if (delayList) pendingList.await() else listOf(first, second)
            override suspend fun memoryReadFile(environmentId: String, path: String) = MemoryDocument(path, path, 1)
            override suspend fun listBotNotes(environmentId: String) = BotNotes(emptyList())
        }
        val controller = MemoryController(client, "m", this)
        controller.load(); runCurrent(); controller.open(first); runCurrent()
        client.delayList = true
        controller.load()
        assertTrue(controller.reader is MemoryReader.Loading)
        runCurrent(); controller.open(second); runCurrent()
        pendingList.complete(listOf(first, second)); runCurrent()
        assertEquals(second, (controller.reader as MemoryReader.Ready).file)
    }

}
