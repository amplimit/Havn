/**
 * WebChat wire protocol — mirrors `lanting-gateway::webchat::{ClientMessage,ServerMessage}`.
 * Keep aligned by hand: this file is the only client-side authority.
 */

export type ClientMessage =
  /** `conversation`: the chat it continues, a new one when the id is new;
   * `edit`: a user turn this is a new version of. */
  | { type: "send"; content: string; conversation?: string; edit?: string; attachments?: Attachment[] }
  /** Another reply in place of reply `turn`, or of the last one. */
  | { type: "regenerate"; conversation?: string; turn?: string }
  | { type: "stop"; conversation?: string }
  | { type: "decide"; id: string; approve: boolean; remember: boolean; note?: string };

/** A button under a message: pressed, its `data` is sent as the next message. */
export type ChoiceButton = { label: string; data: string };

/** A question of several answers: the chosen numbers (from 1, comma-separated) go after `answer`. */
export type ChoicePoll = { question: string; options: string[]; answer: string };

export type ServerMessage =
  /** `broadcast`: sent on its own (heartbeat, cron), not a reply; `conversation`: the chat it answers;
   * `buttons` and `poll`: a question the agent asked (issue #204). */
  | {
      type: "agent_message";
      content: string;
      broadcast?: boolean;
      conversation?: string;
      buttons?: ChoiceButton[][];
      poll?: ChoicePoll;
    }
  | { type: "error"; message: string }
  /** A tool call waits for the owner's approval; `conversation` when it came from a channel. */
  | {
      type: "approval";
      id: string;
      tool: string;
      input: string;
      reason: string;
      conversation?: string;
      /** `network`: a question of the egress proxy about a domain.
       * `memory`: what memory search found for someone else, as JSON
       * `{from, said, query, found}` in `input`. */
      kind?: string;
      /** For `network` (issue #461): the hosts, and the tool the agent ran
       * last, which may be what wants them. */
      network?: { hosts: string[]; source?: string; tool?: string; detail?: string; chat?: string };
    }
  /** The approval request was decided elsewhere or ended. */
  | { type: "approval_closed"; id: string }
  /** A file the agent sent; `url` is under the gateway's API. */
  | { type: "file"; url: string; name: string; caption?: string; conversation?: string }
  /**
   * Text of a model call of the reply being written, as it arrives: `text`
   * goes after the first `at` characters (UTF-16 units) of the call's text,
   * and with `at` 0 is all of it.
   */
  | {
      type: "reply_text";
      call: string;
      text: string;
      at: number;
      conversation?: string;
      /** The call's reasoning, not its reply. */
      thinking?: boolean;
    }
  /** The tool call the reply being written is about to make. */
  | { type: "step"; tool: string; detail: string; conversation?: string }
  /** What the reply just sent saved to or forgot from memory. */
  | { type: "memory"; conversation?: string; turn?: string; changes: MemoryChange[] }
  /** A model titled chat `conversation`. */
  | { type: "chat_title"; conversation: string; title: string }
  /** The answer to a chat command (`/status`, `/undo`, ...): shown, not kept, not a reply. */
  | { type: "notice"; content: string; conversation?: string };

/** A file uploaded to the agent's inbox for a message. */
export type Attachment = {
  path: string;
  name: string;
  media_type: string;
  size: number;
  /** Where its text is, when it was extracted (a PDF). */
  text_path?: string;
  /** A PDF with pages without a text layer: how many it has, how many of
   * them have no text, and those kept as images, by number. */
  scan?: { pages: number; sparse: number; blank?: number; shown: number[] };
  /** A document whose text could not be read, and why. */
  unread?: "encrypted" | "damaged" | "too_large";
};

export type MemoryChange = {
  action: "saved" | "forgot";
  key: string;
  /** What was saved, or what the forgotten entry said, cut short. */
  value: string;
  /** `value` is cut: the entry says more. */
  value_cut?: boolean;
  kind: string;
  /** The entry the change replaced or forgot, and the one it left
   * active: what undoing it puts back and takes out. */
  before?: string;
  after?: string;
  /** Who the saved entry is put in front of. */
  visibility?: "private" | "public";
  /** The agent suggests making it public; only the owner does. */
  suggested_public?: boolean;
};
