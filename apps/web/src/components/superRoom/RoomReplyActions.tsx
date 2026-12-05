import type { RoomMessage } from "@goat/contracts";
import { useState } from "react";
import { useGT } from "gt-react";
import { Button } from "../ui/button";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/popover";

export function RoomReplyActions({
  message,
  members,
  name,
  disabled,
  onReview,
}: {
  message: RoomMessage;
  members: readonly { handle: string }[];
  name: (handle: string) => string;
  disabled: boolean;
  onReview: (seqs: number[], handle: string, instruction: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const gt = useGT();
  const author = message.author;
  if (!author) return null;
  const others = members.filter((m) => m.handle !== author);
  return (
    <div className="mt-2 flex flex-wrap gap-2 text-muted-foreground">
      <Button
        size="xs"
        variant="outline"
        disabled={disabled || !members.some((m) => m.handle === author)}
        onClick={() => onReview([message.seq], author, "")}
      >
        {gt("Follow up")}
      </Button>
      {others.length > 0 && (
        <Popover open={open} onOpenChange={setOpen}>
          <PopoverTrigger disabled={disabled} render={<Button size="xs" variant="outline" />}>
            {gt("Ask for review")}
          </PopoverTrigger>
          <PopoverPopup finalFocus={false} width="auto" align="start" padding="compact">
            <div className="flex flex-col">
              {others.map((m) => (
                <Button
                  key={m.handle}
                  size="xs"
                  variant="ghost"
                  onClick={() => {
                    setOpen(false);
                    onReview([message.seq], m.handle, "");
                  }}
                >
                  {name(m.handle)}
                </Button>
              ))}
            </div>
          </PopoverPopup>
        </Popover>
      )}
    </div>
  );
}
