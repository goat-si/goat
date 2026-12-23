package si.goat.mobile.features.issues

import java.util.Locale

/** EN/KO copy for Forge Issues screens (list, detail, comments, creation, state transitions). */
object IssuesStrings {
    fun isKorean(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.lowercase(Locale.US) == "ko"

    fun title(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "이슈" else "Issues"

    fun searchPlaceholder(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "이슈 검색..." else "Search issues..."

    fun stateOpen(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "열림" else "Open"

    fun stateClosed(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "닫힘" else "Closed"

    fun assignedToMe(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "내게 할당됨" else "Assigned to me"

    fun newIssue(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "새 이슈" else "New issue"

    fun createIssueAction(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "이슈 만들기" else "Create issue"

    fun titleLabel(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "제목" else "Title"

    fun descriptionLabel(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "설명" else "Description"

    fun commentPlaceholder(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "댓글을 입력하세요..." else "Write a comment..."

    fun postComment(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "댓글 작성" else "Post comment"

    fun closeIssue(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "이슈 닫기" else "Close issue"

    fun reopenIssue(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "다시 열기" else "Reopen issue"

    fun editIssue(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "이슈 수정" else "Edit issue"

    fun edit(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "수정" else "Edit"

    fun save(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "저장" else "Save"

    fun labels(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "라벨" else "Labels"

    fun assignees(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "담당자" else "Assignees"

    fun searchLabelsAndPeople(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "라벨과 담당자 검색" else "Search labels and people"

    fun partOfTheList(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "일부만 표시됩니다. 검색해서 찾아보세요." else "Showing part of the list. Search to find more."

    fun longDescriptionLocked(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "설명이 길어서 여기에는 일부만 표시돼요. 뒷부분이 지워지지 않도록 설명은 저장소에서 수정해 주세요."
        else "Only the start of this long description is loaded here. Edit it on the forge so the rest is not lost."

    fun closeReason(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "닫는 이유 선택" else "Choose a close reason"

    fun closeAs(reason: IssueStateReason, locale: Locale = Locale.getDefault()): String =
        if (reason == IssueStateReason.NOT_PLANNED) {
            if (isKorean(locale)) "진행하지 않음으로 닫기" else "Close as not planned"
        } else {
            if (isKorean(locale)) "완료로 닫기" else "Close as completed"
        }

    fun loadMore(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "더 불러오기" else "Load more"

    fun loadOlderComments(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "이전 댓글 불러오기" else "Load older comments"

    fun retry(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "다시 시도" else "Retry"

    fun refresh(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "새로고침" else "Refresh"

    fun cancel(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "취소" else "Cancel"

    fun emptyTitle(state: IssueState, locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) {
            if (state == IssueState.OPEN) "열린 이슈가 없어요" else "닫힌 이슈가 없어요"
        } else {
            if (state == IssueState.OPEN) "No open issues" else "No closed issues"
        }

    fun emptySubtitle(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "검색 조건을 바꾸거나 새 이슈를 만들어 보세요."
        else "Adjust your filters or create a new issue."

    fun noComments(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "아직 댓글이 없어요." else "No comments yet."

    fun noDescription(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "설명이 제공되지 않았습니다." else "No description provided."

    fun bodyTruncatedNotice(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "본문 일부만 표시됩니다. 전체 내용은 저장소에서 확인하세요."
        else "Showing a bounded preview. Open on the forge for full text."

    fun commentCount(count: Int, locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "댓글 ${count}개" else "$count comments"

    fun loading(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "불러오는 중..." else "Loading..."

    fun backContentDescription(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "뒤로" else "Back"

    fun writeAccountUnavailable(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "이슈를 작성할 계정 권한을 확인할 수 없어요." else "Issue write account unavailable."

    fun repositoryUnavailable(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "이슈를 만들 저장소 정보가 없어요." else "Repository is unavailable for creating an issue."

    fun chooseProject(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "프로젝트 선택" else "Choose project"

    fun noRepositories(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "이슈를 볼 저장소가 없어요" else "No repositories found"

    fun noRepositoriesDetail(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "컴퓨터를 연결하고 Git 프로젝트를 추가하면 여기에 이슈가 표시됩니다."
        else "Connect a machine and add a Git project to see its issues here."
}
