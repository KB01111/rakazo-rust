import { describe, expect, it } from "vitest";
import type { PreviewMessageInput } from "./preview-message-bridge.js";
import {
  normalizeBotMessages,
  plainTextFromMarkdown,
  previewMessageText,
} from "./preview-message-bridge.js";
import {
  normalizeBotMessages as publicNormalizeBotMessages,
  plainTextFromMarkdown as publicPlainTextFromMarkdown,
  previewMessageText as publicPreviewMessageText,
} from "./preview-message-text.js";

const labels = { photo: "Photo", attachment: "Attachment", message: "Message" };

const message: PreviewMessageInput = {
  role: "bot",
  blocks: [
    { kind: "text", text: "**Hello**" },
    {
      kind: "file",
      artifactId: "file",
      mimeType: "application/pdf",
      name: "notes.pdf",
      approvalEffectId: "approval",
      instructionUpdate: { before: "old", after: "new" },
    },
  ],
};

describe("preview message bridge", () => {
  it("keeps the public Markdown preview unchanged", () => {
    expect(plainTextFromMarkdown("## Café 😀\n\n**Ready**")).toBe(
      publicPlainTextFromMarkdown("## Café 😀\n\n**Ready**"),
    );
  });

  it("matches the public preview for compact inputs", () => {
    expect(previewMessageText(message, labels)).toBe(
      publicPreviewMessageText(message as never, labels),
    );
  });

  it("matches the public batch for compact inputs", () => {
    expect(normalizeBotMessages([message], labels)).toEqual(
      publicNormalizeBotMessages([message as never], labels),
    );
  });
});
