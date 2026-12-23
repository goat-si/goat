import { ComposerBanner } from "../components/chat/ComposerBanner";
import { Button } from "../components/ui/button";
import { XIcon } from "../components/solar";
import { BotIdentityFace } from "../face/BotIdentityFace.tsx";
import { useHostSelector } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import type { ComposerBotTarget } from "./composerDraftStore.ts";

/**
 * Docked on a bot chat's composer while the message goes to another bot. It stays when that bot is gone from the roster:
 * the host then refuses the message, and it is never sent to this chat's bot instead.
 */
export function ComposerBotTargetBar(props: { readonly target: ComposerBotTarget; readonly onClear: () => void }) {
  const t = useWebT();
  const profile = useHostSelector((snapshot) => snapshot.state.bots[props.target.botId] ?? null, Object.is);
  const name = profile?.name.trim() || props.target.name;
  return (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root data-composer-bot-target={props.target.botId}>
        <ComposerBanner.Row>
          <ComposerBanner.Icon>
            <BotIdentityFace
              bot={{ botId: props.target.botId, face: profile?.face ?? null, role: profile?.role === "main" ? "main" : "member" }}
              size={16}
            />
          </ComposerBanner.Icon>
          <ComposerBanner.Content role="status">
            <span className="min-w-0 truncate">{t("composer.botTarget.sendingTo", { name })}</span>
          </ComposerBanner.Content>
          <ComposerBanner.Actions>
            <Button
              size="icon-xs"
              variant="ghost-muted"
              aria-label={t("composer.botTarget.clear", { name })}
              onMouseDown={(event) => event.preventDefault()}
              onClick={props.onClear}
            >
              <XIcon />
            </Button>
          </ComposerBanner.Actions>
        </ComposerBanner.Row>
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  );
}
