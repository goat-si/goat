package si.goat.mobile.features.settings.projectoverview.servers

import java.util.Locale

/** The words for the codes of the shared core, in English and Korean. */
internal class ProjectServersStrings(private val locale: Locale) {
    private fun pair(en: String, ko: String): String = if (locale.language == "ko") ko else en

    val title get() = pair("Local servers", "로컬 서버")
    val loading get() = pair("Loading the servers", "서버를 불러오는 중")
    val empty get() = pair("Servers that agents start for this project appear here.", "에이전트가 이 프로젝트에서 시작한 서버가 여기에 표시돼요.")
    val retry get() = pair("Try again", "다시 시도")
    val refresh get() = pair("Refresh the servers", "서버 새로 고침")
    val stopAll get() = pair("Stop all", "모두 중지")
    val cancel get() = pair("Cancel", "취소")
    val kept get() = pair("Kept running", "계속 실행")
    val copyUrl get() = pair("Copy URL", "URL 복사")
    val copied get() = pair("Copied", "복사했어요")
    val restart get() = pair("Restart", "다시 시작")
    val stop get() = pair("Stop", "중지")
    val remove get() = pair("Remove", "제거")
    val keepRunning get() = pair("Keep running", "계속 실행")
    val keepDetail get() = pair(
        "It stays on past the idle limit. Only a person can set this.",
        "유휴 한도가 지나도 켜져 있어요. 사람만 설정할 수 있어요.",
    )
    val resetIdle get() = pair("Reset idle timer", "유휴 타이머 초기화")
    val resetIdleDetail get() = pair("Counts as use, so the idle limit starts over.", "사용한 것으로 처리되어 유휴 한도를 처음부터 다시 세요.")
    val idleWasReset get() = pair("The idle limit started over.", "유휴 한도를 처음부터 다시 세고 있어요.")
    val output get() = pair("Output", "출력")
    val readingOutput get() = pair("Reading the output", "출력을 읽는 중")
    val noOutput get() = pair("No output yet.", "아직 출력이 없어요.")
    val outputCut get() = pair("Only the end is shown.", "마지막 부분만 표시돼요.")
    val refreshOutput get() = pair("Refresh the output", "출력 새로 고침")
    val copyOutput get() = pair("Copy the output", "출력 복사")
    val readOnly get() = pair("This phone may only look at the servers of this computer.", "이 휴대폰에서는 이 컴퓨터의 서버를 보기만 할 수 있어요.")
    val keepNotAllowed get() = pair("This phone may not change settings on this computer.", "이 휴대폰에서는 이 컴퓨터의 설정을 바꿀 수 없어요.")

    fun title(place: String?): String = listOfNotNull(title, place).joinToString(" \u00b7 ")

    fun onlyThere(computer: String): String =
        pair("This address opens only on $computer.", "이 주소는 $computer 컴퓨터에서만 열려요.")

    fun status(key: String): String = when (key) {
        "starting" -> pair("Starting", "시작하는 중")
        "running" -> pair("Running", "실행 중")
        "stopped" -> pair("Stopped", "중지됨")
        "crashed" -> pair("Crashed", "비정상 종료")
        else -> pair("Unknown state", "알 수 없는 상태")
    }

    fun reason(key: String?, exitCode: Int?): String? = when (key) {
        null -> null
        "exited" -> if (exitCode == null || exitCode == 0) pair("It ended by itself.", "스스로 종료됐어요.")
        else pair("It ended with exit code $exitCode.", "종료 코드 ${exitCode}(으)로 끝났어요.")
        "idle_timeout" -> pair("Nobody used it, so it was stopped.", "사용하지 않아 중지됐어요.")
        "loopback_unverified" -> pair("GOAT could not check where it listens, so it was stopped.", "어디에서 접속을 받는지 확인할 수 없어 중지됐어요.")
        "loopback_violation" -> pair("Other devices could have reached it, so it was stopped.", "다른 기기에서 접속할 수 있어 중지됐어요.")
        "memory_limit_exceeded" -> pair("It used too much memory, so it was stopped.", "메모리를 너무 많이 써서 중지됐어요.")
        "signaled" -> pair("A signal ended it.", "시그널을 받아 끝났어요.")
        "start_failed" -> pair("It could not start.", "시작하지 못했어요.")
        "terminal_lost" -> pair("GOAT lost its process.", "GOAT가 프로세스를 놓쳤어요.")
        else -> pair("Update GOAT to see why it ended.", "종료된 이유를 보려면 GOAT를 업데이트해 주세요.")
    }

    fun memory(mib: Int): String = pair("$mib MB of memory", "메모리 ${mib}MB")

    fun promptTitle(prompt: ProjectServerPrompt): String = when (prompt) {
        is ProjectServerPrompt.Remove -> pair("Remove ${prompt.server.name}?", "${prompt.server.name} 서버를 제거할까요?")
        is ProjectServerPrompt.Keep -> pair("Keep ${prompt.server.name} running?", "${prompt.server.name} 서버를 계속 실행할까요?")
        ProjectServerPrompt.StopAll -> pair("Stop all servers?", "모든 서버를 중지할까요?")
    }

    fun promptBody(prompt: ProjectServerPrompt, computer: String, place: String): String = when (prompt) {
        is ProjectServerPrompt.Remove -> if (prompt.confirm == "removes") {
            pair("It leaves the list with its last output.", "마지막 출력과 함께 목록에서 사라져요.")
        } else {
            pair("It is stopped and leaves the list with its output.", "중지되고 출력과 함께 목록에서 사라져요.")
        }
        is ProjectServerPrompt.Keep -> pair(
            "It runs past the idle limit and uses memory on $computer. The memory and address limits still end it.",
            "유휴 한도가 지나도 실행되며 $computer 컴퓨터의 메모리를 사용해요. 메모리와 주소 제한을 넘으면 그래도 종료돼요.",
        )
        ProjectServerPrompt.StopAll -> pair(
            "This stops every local server of this project on $place, also those kept running.",
            "$place 에서 이 프로젝트의 로컬 서버를 모두 중지해요. 계속 실행으로 둔 서버도 중지돼요.",
        )
    }

    fun promptConfirm(prompt: ProjectServerPrompt): String = when (prompt) {
        is ProjectServerPrompt.Remove -> remove
        is ProjectServerPrompt.Keep -> keepRunning
        ProjectServerPrompt.StopAll -> stopAll
    }

    fun problem(problem: ProjectServersProblem): String = when (problem) {
        is ProjectServersProblem.Refused -> problem.message
        is ProjectServersProblem.Unsure -> pair(
            "${problem.message} It may still have happened. Check the state before you try again.",
            "${problem.message} 이미 처리됐을 수 있어요. 다시 시도하기 전에 상태를 확인해 주세요.",
        )
        ProjectServersProblem.Gone -> pair("This server is no longer on the list.", "이 서버는 더 이상 목록에 없어요.")
        ProjectServersProblem.NotSent -> pair("This step could not be sent.", "이 작업을 보내지 못했어요.")
        ProjectServersProblem.Unreadable -> pair("This phone cannot read the computer's answer.", "컴퓨터의 답을 이 휴대폰에서 읽을 수 없어요.")
    }
}
