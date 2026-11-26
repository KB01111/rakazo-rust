import type { MessageBlock, ReplyPreview } from "@rakazo/contracts";
import { isQuestionAskBlock } from "../asks/ask-kind.js";
import { plainTextFromMarkdown as markdownPlainTextFromMarkdown } from "./markdown-plain.js";
import { isDeliveryMessage } from "./message-visibility.js";

export function plainTextFromMarkdown(
  markdown: string,
  options: { maxSource?: number } = {},
): string {
  return markdownPlainTextFromMarkdown(markdown, options);
}

/** Bound the source considered when deriving a reply excerpt. */
export const MAX_QUOTABLE_SOURCE_LENGTH = 100_000;

const REPLY_LINE_BREAK = /\r\n?|\n/u;

/** The first nonblank reply line, capped without splitting a surrogate pair. */
export function compactReplyExcerpt(text: string): string {
  const first = text
    .split(REPLY_LINE_BREAK)
    .map((line) => line.trim())
    .find(Boolean);
  const excerpt = (first ?? "").slice(0, 280);
  return /[\uD800-\uDBFF]$/u.test(excerpt) ? excerpt.slice(0, -1) : excerpt;
}

/** Pick only metadata from validated parent blocks, preferring a photo over a file. */
export function replyAttachment(blocks: MessageBlock[]): ReplyPreview["attachment"] {
  const block =
    blocks.find((block) => block.kind === "image") ?? blocks.find((block) => block.kind === "file");
  if (!block || (block.kind !== "image" && block.kind !== "file")) return undefined;
  return {
    kind: block.kind,
    artifactId: block.artifactId,
    mimeType: block.mimeType,
    name: block.name,
  };
}

/**
 * A message's text for a reply line before the server's preview arrives. Channel
 * messages show their text alone, matching the server-owned preview.
 */
export function previewMessageText(
  message: { role: string; blocks: MessageBlock[] },
  labels: { photo: string; attachment: string; message: string },
): string {
  if (isDeliveryMessage(message.blocks)) return labels.message;
  const text = message.blocks
    .map((block) => {
      if (block.kind === "channel_message") return block.text;
      if (block.kind === "text") {
        // Bot text is Markdown; user text is already plain.
        return message.role === "bot" ? plainTextFromMarkdown(block.text) : block.text;
      }
      return "";
    })
    .filter(Boolean)
    .join(" ")
    .trim();
  if (text) return text;
  for (const block of message.blocks) {
    if (block.kind === "ask" && isQuestionAskBlock(block)) {
      const excerpt = compactReplyExcerpt(block.text.slice(0, MAX_QUOTABLE_SOURCE_LENGTH));
      if (excerpt) return excerpt;
    }
  }
  const attachment = replyAttachment(message.blocks);
  if (attachment)
    return attachment.kind === "image" ? labels.photo : attachment.name || labels.attachment;
  return labels.message;
}

export type BotMessagePreview = {
  text: string;
  attachment?: ReplyPreview["attachment"];
};

/** Preview several messages in one caller-owned batch, preserving order and duplicates. */
export function normalizeBotMessages(
  messages: readonly { role: string; blocks: MessageBlock[] }[],
  labels: { photo: string; attachment: string; message: string },
): BotMessagePreview[] {
  return messages.map((message) => {
    const text = previewMessageText(message, labels);
    const attachment = replyAttachment(message.blocks);
    return attachment ? { text, attachment } : { text };
  });
}
