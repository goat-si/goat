//! What a call shows and says when the Codex turn behind the voice is in trouble (#7453): one work
//! card per turn, which every page and phone already draws, and the same words spoken.
use super::*;
use goat2_contracts::{LiveV2WorkState as State, LiveVoiceServerEvent};
use goat2_engine_codex::realtime::{DelegatedTurn, TurnFault};

/// The host writes these words, so they follow the language the call was started in.
struct Words {
    connection: &'static str,
    sign_in: &'static str,
    usage_limit: &'static str,
    provider: &'static str,
    retrying: &'static str,
    failed: &'static str,
    recovered: &'static str,
    interrupted: &'static str,
}

const EN: Words = Words {
    connection: "Codex can't reach its model.",
    sign_in: "Codex's sign-in was refused.",
    usage_limit: "Codex hit its usage limit.",
    provider: "Codex ran into a problem.",
    retrying: " Retrying.",
    failed: " The work failed.",
    recovered: "Codex finished after retrying.",
    interrupted: "Codex's work was stopped.",
};
const KO: Words = Words {
    connection: "Codex가 모델에 연결하지 못하고 있어요.",
    sign_in: "Codex 로그인이 거부됐어요.",
    usage_limit: "Codex 사용 한도에 도달했어요.",
    provider: "Codex에 문제가 생겼어요.",
    retrying: " 다시 시도하는 중이에요.",
    failed: " 작업에 실패했어요.",
    recovered: "Codex가 다시 시도해서 작업을 마쳤어요.",
    interrupted: "Codex 작업이 중단됐어요.",
};
const JA: Words = Words {
    connection: "Codexがモデルに接続できません。",
    sign_in: "Codexのサインインが拒否されました。",
    usage_limit: "Codexの使用上限に達しました。",
    provider: "Codexで問題が発生しました。",
    retrying: "再試行しています。",
    failed: "作業は失敗しました。",
    recovered: "Codexは再試行して作業を完了しました。",
    interrupted: "Codexの作業は中断されました。",
};
const ZH: Words = Words {
    connection: "Codex 无法连接到模型。",
    sign_in: "Codex 的登录被拒绝。",
    usage_limit: "Codex 已达到使用上限。",
    provider: "Codex 出现了问题。",
    retrying: "正在重试。",
    failed: "任务失败。",
    recovered: "Codex 重试后完成了任务。",
    interrupted: "Codex 的任务已中断。",
};
const DE: Words = Words {
    connection: "Codex erreicht sein Modell nicht.",
    sign_in: "Die Anmeldung von Codex wurde abgelehnt.",
    usage_limit: "Codex hat sein Nutzungslimit erreicht.",
    provider: "Bei Codex ist ein Problem aufgetreten.",
    retrying: " Neuer Versuch läuft.",
    failed: " Die Aufgabe ist fehlgeschlagen.",
    recovered: "Codex ist nach erneutem Versuch fertig geworden.",
    interrupted: "Die Aufgabe von Codex wurde gestoppt.",
};
const ES: Words = Words {
    connection: "Codex no puede conectarse a su modelo.",
    sign_in: "Se rechazó el inicio de sesión de Codex.",
    usage_limit: "Codex alcanzó su límite de uso.",
    provider: "Codex tuvo un problema.",
    retrying: " Reintentando.",
    failed: " El trabajo falló.",
    recovered: "Codex terminó después de reintentar.",
    interrupted: "El trabajo de Codex se detuvo.",
};
const FR: Words = Words {
    connection: "Codex n'arrive pas à joindre son modèle.",
    sign_in: "La connexion au compte Codex a été refusée.",
    usage_limit: "Codex a atteint sa limite d'utilisation.",
    provider: "Codex a rencontré un problème.",
    retrying: " Nouvelle tentative en cours.",
    failed: " La tâche a échoué.",
    recovered: "Codex a terminé après une nouvelle tentative.",
    interrupted: "La tâche de Codex a été interrompue.",
};
const PT: Words = Words {
    connection: "O Codex não consegue acessar o modelo.",
    sign_in: "O login do Codex foi recusado.",
    usage_limit: "O Codex atingiu o limite de uso.",
    provider: "O Codex teve um problema.",
    retrying: " Tentando de novo.",
    failed: " O trabalho falhou.",
    recovered: "O Codex terminou depois de tentar de novo.",
    interrupted: "O trabalho do Codex foi interrompido.",
};
const RU: Words = Words {
    connection: "Codex не может подключиться к модели.",
    sign_in: "Вход в Codex отклонён.",
    usage_limit: "Codex достиг лимита использования.",
    provider: "В Codex возникла проблема.",
    retrying: " Повторная попытка.",
    failed: " Задача не выполнена.",
    recovered: "Codex выполнил задачу после повторной попытки.",
    interrupted: "Задача Codex остановлена.",
};

/// What the call says about a turn, in the language of locale ("ko-KR", "pt_BR"); English for any other.
fn words(state: DelegatedTurn, locale: Option<&str>) -> String {
    let language = locale.and_then(|l| l.split(['-', '_']).next());
    let w = match language.map(str::to_ascii_lowercase).as_deref() {
        Some("ko") => &KO,
        Some("ja") => &JA,
        Some("zh") => &ZH,
        Some("de") => &DE,
        Some("es") => &ES,
        Some("fr") => &FR,
        Some("pt") => &PT,
        Some("ru") => &RU,
        _ => &EN,
    };
    let why = |fault| match fault {
        TurnFault::Connection => w.connection,
        TurnFault::SignIn => w.sign_in,
        TurnFault::UsageLimit => w.usage_limit,
        TurnFault::Provider => w.provider,
    };
    match state {
        DelegatedTurn::Retrying(fault) => format!("{}{}", why(fault), w.retrying),
        DelegatedTurn::Failed(fault) => format!("{}{}", why(fault), w.failed),
        DelegatedTurn::Recovered => w.recovered.to_owned(),
        DelegatedTurn::Interrupted => w.interrupted.to_owned(),
    }
}

/// The same words in a v1 call. Its only error event ends the call, so they join the transcript.
pub(in super::super) fn v1_caption(
    session_id: &str,
    turn_id: u64,
    state: DelegatedTurn,
    locale: Option<&str>,
) -> LiveVoiceServerEvent {
    LiveVoiceServerEvent::TranscriptDone {
        session_id: session_id.to_owned(),
        turn_id,
        role: "assistant".into(),
        text: words(state, locale),
    }
}

#[derive(Default)]
pub(super) struct TurnCards {
    locale: Option<String>,
    /// A card only moves forward, so its revisions come from one counter.
    revision: u32,
}

impl TurnCards {
    pub(super) fn new(locale: Option<String>) -> Self {
        Self {
            locale,
            revision: 0,
        }
    }
}

impl Call {
    pub(super) fn turn(&mut self, turn: &str, state: DelegatedTurn) -> LiveResult<()> {
        let text = words(state, self.turns.locale.as_deref());
        self.turns.revision = self.turns.revision.saturating_add(1);
        let target = lock(&self.target).clone();
        lock(&self.recorder).work(LiveV2Work {
            job_id: id(format!("codex-turn:{turn}"))?,
            revision: self.turns.revision,
            state: match state {
                DelegatedTurn::Retrying(_) => State::Running,
                DelegatedTurn::Failed(_) => State::Failed,
                DelegatedTurn::Recovered => State::Succeeded,
                DelegatedTurn::Interrupted => State::Cancelled,
            },
            target_ref: id(target)?,
            title: LiveV2Input::new(text.clone()).ok_or(Code::InvalidFrame)?,
            activity: None,
            summary: None,
            links: vec![],
            request_id: None,
            approval: None,
            actions: vec![],
            notice_id: None,
            result_code: None,
        });
        // Only trouble interrupts the conversation. The answer itself tells that the work went on.
        if let (DelegatedTurn::Retrying(_) | DelegatedTurn::Failed(_), Some(bridge)) =
            (state, self.media.bridge.clone())
        {
            let revision = self.revision;
            self.actions.spawn(async move {
                let spoken = timeout(
                    super::super::APPEND_CONTEXT_TIMEOUT,
                    bridge.append_speech(text),
                )
                .await;
                if !matches!(spoken, Ok(Ok(true))) {
                    tracing::warn!("Codex did not take a spoken notice, so the call only shows it");
                }
                Completion {
                    revision,
                    tool: None,
                    result: Ok(Action::Saved),
                }
            });
        }
        Ok(())
    }
}
