// S5c-C2 copy (web and mobile) for the inline model dock and the reply caption (PRD v3 §2.4 B1-B3), English and Korean (the owner's
// register). One verified cause per dock, one action; nothing here promises a send that is not queued anywhere.
import type { ModelDockAction, ModelDockPlan } from "./botModelPolicy.ts";

export type ModelDockLocale = "en" | "ko";

export interface ModelDockFacts {
  readonly provider: string;
  readonly model: string;
  readonly options: string;
  readonly machine: string | null;
  readonly lastChecked: string | null;
}

export interface ModelDockText {
  readonly title: string;
  readonly detail: string | null;
}

export function modelDockText(variant: ModelDockPlan["variant"], f: ModelDockFacts, locale: ModelDockLocale): ModelDockText {
  const ko = locale === "ko";
  const machine = f.machine ?? (ko ? "이 기기" : "This machine");
  switch (variant) {
    case "checking":
    case "unknown":
      return ko
        ? { title: "연결과 모델 확인 중", detail: "확인이 끝날 때까지 메시지는 입력창에 그대로 있어요." }
        : { title: "Checking connection and model", detail: "Your message stays in the box until the check finishes." };
    case "offline":
      // The provider is off or its check failed on that machine; the machine itself is not said to be down.
      return ko
        ? { title: `${machine}에서 ${f.provider}를 지금 쓸 수 없어요`, detail: "제공자가 꺼져 있거나 마지막 확인에 실패했어요. 다시 확인하면 같은 모델로 보내요." }
        : { title: `${f.provider} isn't reachable on ${machine.toLowerCase() === "this machine" ? "this machine" : machine}`, detail: "The provider is turned off or its last check failed. Check again to send on the same model." };
    case "machine_offline":
      return {
        title: ko
          ? f.lastChecked ? `${machine} 오프라인 · 마지막 확인 ${f.lastChecked}` : `${machine} 오프라인`
          : f.lastChecked ? `${machine} offline · last checked ${f.lastChecked}` : `${machine} offline`,
        detail: ko ? "이 봇은 이 기기에서 답해요. 다시 연결되면 메시지를 보낼 수 있어요." : "This bot answers on this machine. Send your message once it's back.",
      };
    case "unauthenticated":
      return ko
        ? { title: `${f.provider} 로그인이 필요해요`, detail: "로그인하면 같은 모델로 다시 보낼 수 있어요." }
        : { title: `${f.provider} is signed out`, detail: "Sign in, then send again on the same model." };
    case "not_installed":
      return ko
        ? { title: `이 기기에 ${f.provider}가 설치되어 있지 않아요`, detail: null }
        : { title: `${f.provider} isn't installed on this machine`, detail: null };
    case "model_unavailable":
      return ko
        ? { title: `${f.model}을(를) 지금 쓸 수 없어요`, detail: "봇의 모델은 바꾸지 않아요. 이번 답만 다른 모델로 받을 수 있어요." }
        : { title: `${f.model} isn't available right now`, detail: "The bot keeps its model. You can get this one reply from another model." };
    case "options_unsupported":
      return ko
        ? { title: `${f.model}은(는) ${f.options} 설정을 지원하지 않아요`, detail: "봇의 설정은 그대로 두고 이번 답만 지원되는 설정으로 받을 수 있어요." }
        : { title: `${f.model} doesn't support ${f.options}`, detail: "The bot keeps its settings. You can get this one reply without them." };
    case "worker_only_model":
      return ko
        ? { title: "대화용 기기에 모델이 없어요", detail: "작업 모델은 워커에서 사용 가능" }
        : { title: "Model unavailable on chat machine", detail: "The work model is available on workers" };
    case "cross_provider_unsupported":
      return ko
        ? { title: "이 호스트는 아직 다른 제공자로 한 번만 답할 수 없어요", detail: "제공자를 바꾸려면 봇 설정에서 봇의 모델을 바꾸세요." }
        : { title: "This host can't answer one reply on another provider yet", detail: "To switch providers, change the bot's model in Bot settings." };
    case "refusal_other":
      return ko ? { title: `${f.model}을(를) 지금 쓸 수 없어요`, detail: null } : { title: `${f.model} can't run right now`, detail: null };
  }
}

export function modelDockActionLabel(action: ModelDockAction, locale: ModelDockLocale): string {
  const ko = locale === "ko";
  switch (action) {
    case "sign_in": return ko ? "로그인하기" : "Sign in";
    case "setup_guide": return ko ? "설치 안내" : "Setup guide";
    case "use_for_reply": return ko ? "이 모델로 한 번 답하기" : "Use for this reply";
    case "view_models": return ko ? "사용 가능한 모델 보기" : "View available models";
    case "choose_chat_model": return ko ? "대화 모델 선택" : "Choose chat model";
    case "bot_settings": return ko ? "봇 설정" : "Bot settings";
    case "reconnect_machine": return ko ? "기기 다시 연결" : "Reconnect machine";
    case "check_again": return ko ? "다시 확인" : "Check again";
  }
}

export const replyOverrideModelLabel = (locale: ModelDockLocale): string => (locale === "ko" ? "이번 답 모델" : "Model for this reply");

/** The caption's label for how this reply came to run on another model than the bot's own. */
export function replyFallbackLabel(kind: "approved_fallback" | "reply_override", locale: ModelDockLocale): string {
  if (kind === "approved_fallback") return locale === "ko" ? "백업 모델" : "Backup model";
  return locale === "ko" ? "이번 답만" : "This reply only";
}

export const replyCaptionAriaPrefix = (locale: ModelDockLocale): string => (locale === "ko" ? "실행 정보" : "Ran on");
