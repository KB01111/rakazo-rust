import type { MessageAuthor, MessageBlock, ReplyPreview } from "@rakazo/contracts";
import { MessageAuthorSchema, ReplyPreviewSchema } from "@rakazo/contracts";
import { displayName } from "../bots/display-name.js";
import type { ThreadItem, VoiceChatMessage } from "../calls/voice-chat-groups.js";
import { messageReaction } from "./message-reactions.js";
import { isPeerReceiptBlocks } from "./message-visibility.js";

export {
  compactReplyExcerpt,
  MAX_QUOTABLE_SOURCE_LENGTH,
  normalizeBotMessages,
  previewMessageText,
  replyAttachment,
} from "./preview-message-text.js";

const REPLY_LINE_BREAK = /\r\n?|\n/u;

type ReplyMetadata = {
  replyToMessageId?: string;
  replyQuote?: string;
  replyPreview?: ReplyPreview | null;
};

/** Updates may omit reply metadata; retain it until an authoritative value arrives. */
export function replyMetadata(
  payload: Record<string, unknown>,
  previous?: ReplyMetadata,
): ReplyMetadata {
  const preview = ReplyPreviewSchema.nullable().safeParse(payload.replyPreview);
  return {
    replyToMessageId:
      typeof payload.replyToMessageId === "string"
        ? payload.replyToMessageId
        : previous?.replyToMessageId,
    replyQuote: typeof payload.replyQuote === "string" ? payload.replyQuote : previous?.replyQuote,
    replyPreview: preview.success ? preview.data : previous?.replyPreview,
  };
}

/** The author a live message event carries; updates omit it, so keep the known one. */
export function payloadAuthor(
  payload: Record<string, unknown>,
  previous?: { author?: MessageAuthor },
): { author?: MessageAuthor } {
  const parsed = MessageAuthorSchema.safeParse(payload.author);
  const author = parsed.success ? parsed.data : previous?.author;
  return author ? { author } : {};
}

/** Someone else in a shared space; my own messages and unknown senders stay unnamed. */
export function otherAuthor(
  author: MessageAuthor | undefined,
  meId: string | undefined,
): MessageAuthor | undefined {
  return author && meId && author.id !== meId ? author : undefined;
}

type SenderMessage = VoiceChatMessage & { author?: MessageAuthor; botId?: string };

/** Later messages in a visible sender group do not need another sender header. */
export function continuedSenderMessageIds(
  items: readonly ThreadItem<SenderMessage>[],
  separatorIds: ReadonlySet<string>,
  unreadDividerId: string | null,
  canShowSender?: (message: SenderMessage) => boolean,
): Set<string> {
  const continued = new Set<string>();
  let previousRole: string | undefined;
  let previousSender: string | undefined;
  for (const item of items) {
    if (
      item.kind === "voiceChat" ||
      isPeerReceiptBlocks(item.message.blocks) ||
      canShowSender?.(item.message) === false
    ) {
      previousSender = undefined;
      continue;
    }
    const { id, role, botId, author } = item.message;
    const sender = role === "bot" ? botId : role === "user" ? author?.id : undefined;
    if (
      sender &&
      sender === previousSender &&
      role === previousRole &&
      !separatorIds.has(id) &&
      id !== unreadDividerId
    ) {
      continued.add(id);
    }
    previousRole = role;
    previousSender = sender;
  }
  return continued;
}

/**
 * A message that leaves the chat unread for this viewer until they read it: a bot's, or one
 * someone else in the space wrote. Their own never does. Takes a stored message or a live
 * event's payload.
 */
export function messageUnreadFor(
  message: { role?: unknown; author?: unknown },
  meId: string | undefined,
) {
  return (
    message.role === "bot" ||
    (message.role === "user" && Boolean(otherAuthor(payloadAuthor(message).author, meId)))
  );
}

/**
 * Whether a person's message alerts the rest of the space, by push or on the desktop: typed
 * text does; a spoken call turn, a reaction or a file sent alone does not.
 */
export function memberMessageAlerts(message: {
  callId?: unknown;
  blocks?: unknown;
  replyToMessageId?: unknown;
}): boolean {
  const blocks = (Array.isArray(message.blocks) ? message.blocks : []) as MessageBlock[];
  const replyToMessageId =
    typeof message.replyToMessageId === "string" ? message.replyToMessageId : undefined;
  return (
    typeof message.callId !== "string" &&
    !messageReaction({ role: "user", blocks, replyToMessageId }) &&
    blocks.some(
      (block) =>
        block &&
        typeof block === "object" &&
        "text" in block &&
        typeof block.text === "string" &&
        block.text.trim() !== "",
    )
  );
}

export function replyLineText(quote?: string, preview?: string, fallback?: string): string {
  return quote
    ? quote.replace(/\s+/gu, " ")
    : (preview || fallback || "").split(REPLY_LINE_BREAK, 1)[0] || "";
}

export function replyLabel(
  quote: string | null | undefined,
  text: string | undefined,
  attachment: ReplyPreview["attachment"],
  labels: { photo: string; attachment: string },
): string {
  // Older sends persisted the image filename/agent placeholder as a quote.
  const legacyImageQuote =
    attachment?.kind === "image" &&
    !text &&
    (quote === attachment.name || quote === `[image: ${attachment.name}]`);
  return replyLineText(
    legacyImageQuote ? undefined : (quote ?? undefined),
    text,
    attachment?.kind === "image" ? labels.photo : attachment?.name || labels.attachment,
  );
}

/**
 * Who wrote a message relayed from an outside channel. Those arrive as user messages, so a reply
 * to one names its sender rather than "You".
 */
export function channelMessageSender(blocks: MessageBlock[]): string | undefined {
  const block = blocks.find((candidate) => candidate.kind === "channel_message");
  return block?.kind === "channel_message"
    ? displayName(block.fromLabel, "") || undefined
    : undefined;
}

/** A message sent from an open page replies to the page's card but shows no quote of it. */
export function isPageOriginReply(message: {
  replyQuote?: string | null;
  replyPreview?: ReplyPreview | null;
}): boolean {
  return message.replyPreview?.page === true && !message.replyQuote;
}
