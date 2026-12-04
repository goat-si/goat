import type { useGT } from "gt-react";

type Translate = ReturnType<typeof useGT>;

export function roomDisplayName(
  gt: Translate,
  room: { title?: string | null; ordinal?: number } | undefined,
  project: { title: string; isScratch?: boolean } | undefined,
) {
  if (room?.title != null) return room.title;
  const projectTitle = project && !project.isScratch ? project.title : undefined;
  if (room?.ordinal) {
    return projectTitle
      ? gt("Super room #{number} · {project}", { number: room.ordinal, project: projectTitle })
      : gt("Super room #{number}", { number: room.ordinal });
  }
  return projectTitle ? gt("Super room · {project}", { project: projectTitle }) : gt("Super room");
}

// Older servers and persisted delivery records carry English diagnostic messages.
export function roomErrorText(gt: Translate, raw: string, memberName?: (handle: string) => string) {
  const message = raw.replace(/^(?:SuperRoomError|Error): /, "");
  switch (message) {
    case "Choose an available model.":
      return gt("Choose an available model.");
    case "Choose an available model option.":
      return gt("Choose an available model option.");
    case "This address belongs to a different provider in the existing room.":
      return gt("This address belongs to a different provider in the existing room.");
    case "Room unavailable.":
      return gt("Room unavailable.");
    case "A room ID is required.":
      return gt("A room ID is required.");
    case "No room delivery to retry.":
      return gt("No room delivery to retry.");
    case "The queued message has changed.":
      return gt("The queued message has changed.");
    case "This message is no longer queued.":
      return gt("This message is no longer queued.");
    case "Choose an available room member.":
      return gt("Choose an available room member.");
    case "Provider is unavailable.":
      return gt("Provider is unavailable.");
    case "This handoff is no longer waiting for dispatch.":
      return gt("This handoff is no longer waiting for dispatch.");
    case "Resume Super mode first.":
      return gt("Resume Super mode first.");
    case "This delivery is no longer retryable. Send a new mention.":
      return gt("This delivery is no longer retryable. Send a new mention.");
    case "This provider is no longer available in the project.":
      return gt("This provider is no longer available in the project.");
    case "This message ID was already used.":
      return gt("This message ID was already used.");
    case "Choose a recipient for the referenced reply.":
      return gt("Choose a recipient for the referenced reply.");
    case "A referenced reply is unavailable in this room.":
      return gt("A referenced reply is unavailable in this room.");
    case "Choose a member or save this message as a note.":
      return gt("Choose a member or save this message as a note.");
    case "Could not store the message.":
      return gt("Could not store the message.");
    case "This handoff is no longer running.":
      return gt("This handoff is no longer running.");
    case "Super rooms are unavailable on this server.":
      return gt("Super rooms are unavailable on this server.");
    case "Could not access the project room.":
      return gt("Could not access the project room.");
    case "Project no longer exists.":
      return gt("Project no longer exists.");
    case "Open the member thread and restore Supervised mode before retrying.":
      return gt("Open the member thread and restore Supervised mode before retrying.");
    case "Could not confirm whether the member run stopped. It may still be running.":
      return gt("Could not confirm whether the member run stopped. It may still be running.");
    case "Member run is missing.":
      return gt("Member run is missing.");
    case "Invalid room history cursor":
      return gt("Invalid room history cursor");
    case "cancelled":
      return gt("Cancelled");
    case "failed":
      return gt("Failed");
    case "interrupted":
      return gt("Stopped");
    case "rolled_back":
      return gt("Run rolled back");
    case "An approval was declined during this run. The member did not publish a reply.":
      return gt("An approval was declined during this run. The member did not publish a reply.");
    case "The member finished without publishing a ROOM_REPLY.":
      return gt("The member finished without publishing a reply.");
  }
  const missing = /^Missing required results: (.+)\.$/.exec(message);
  if (missing?.[1]) {
    const results = missing[1].replace(/@([\w-]+)(?= \(#\d+\))/g, (mention, handle: string) =>
      memberName ? "@" + memberName(handle) : mention,
    );
    return gt("Missing required results: {results}.", { results });
  }
  const unconfirmed = /^Could not confirm that run (.+) stopped\. It may still be running\.$/.exec(
    message,
  );
  if (unconfirmed?.[1])
    return gt("Could not confirm that run {runId} stopped. It may still be running.", {
      runId: unconfirmed[1],
    });
  const run = /^Run (\S+) is not currently interruptible\.$/.exec(message);
  if (run?.[1]) return gt("Run {runId} cannot be stopped right now.", { runId: run[1] });
  const mention =
    /^Unknown or unavailable provider @(.+)\. Choose an address from the room suggestions\.$/.exec(
      message,
    );
  if (mention?.[1])
    return gt(
      "Unknown or unavailable provider @{handle}. Choose an address from the room suggestions.",
      { handle: mention[1] },
    );
  return raw;
}
