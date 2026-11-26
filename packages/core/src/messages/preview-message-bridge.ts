import type { MessageBlock, ReplyPreview } from "@rakazo/contracts";
import {
  normalizeBotMessages as normalizePublicBotMessages,
  plainTextFromMarkdown as publicPlainTextFromMarkdown,
  previewMessageText as publicPreviewMessageText,
} from "./preview-message-text.js";

/** Only the block fields read by preview derivation and attachment classification. */
export type PreviewBlockInput = {
  kind: string;
  text?: unknown;
  input?: unknown;
  approvalEffectId?: unknown;
  instructionUpdate?: unknown;
  artifactId?: unknown;
  mimeType?: unknown;
  name?: unknown;
};

export type PreviewMessageInput = {
  role: string;
  blocks: PreviewBlockInput[];
};

export type PreviewLabels = {
  photo: string;
  attachment: string;
  message: string;
};

export type BotMessagePreviewInput = {
  text: string;
  attachment?: ReplyPreview["attachment"];
};

type PublicMessage = { role: string; blocks: MessageBlock[] };

/** Markdown projection used by the preview bridge. */
export function plainTextFromMarkdown(
  markdown: string,
  options: { maxSource?: number } = {},
): string {
  return publicPlainTextFromMarkdown(markdown, options);
}

/** Compact bridge surface; the public preview API remains unchanged. */
export function previewMessageText(message: PreviewMessageInput, labels: PreviewLabels): string {
  return publicPreviewMessageText(message as PublicMessage, labels);
}

/** Compact batch bridge surface, preserving the public result contract. */
export function normalizeBotMessages(
  messages: readonly PreviewMessageInput[],
  labels: PreviewLabels,
): BotMessagePreviewInput[] {
  return normalizePublicBotMessages(messages as readonly PublicMessage[], labels);
}
