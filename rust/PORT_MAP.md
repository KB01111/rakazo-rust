# Port map: rakazo

3 of 566 units have a Rust port; no original changed since it was recorded.

## Ports

| Unit | Crate | In Rust | Kept in the original | Cases | Last diff | Original |
| --- | --- | --- | --- | ---: | ---: | --- |
| `packages/contracts/src/text/` | `rust/units/contracts-text` | `linkLabel`, `droppedTableHtmlText`, `decodeHtmlEntities`, `trimEndChars`, `trimStartChars` | - | 1323 | 1323/1323 | unchanged |
| `packages/core/src/messages/preview-message-bridge.ts` | `rust/units/core-message-preview` | `plainTextFromMarkdown`, `previewMessageText`, `normalizeBotMessages` | `compactReplyExcerpt`, `replyAttachment` | 1038 | 1038/1038 | unchanged |
| `packages/core/src/primitives/search.ts` | `rust/units/api-message-search` | `searchMessageTextRows` | `extractLinksFromText`, `matchesSearchQuery`, `escapeSearchWildcards`, `escapeJsonSearchWildcards`, `originalLowercaseOffset`, `snippetAroundMatch`, `searchHitThreadTarget`, `searchHitListKey`, `dedupeSearchHits` | 315 | 315/315 | unchanged |

## Not ported yet

In the order `analyze` suggests.

| Unit | Status | Lines | Exports | Readiness |
| --- | --- | ---: | ---: | ---: |
| `packages/logging/src/bounded-event.ts` | ready | 74 | 1 | 95 |
| `packages/i18n/src/cron.ts` | ready | 70 | 3 | 94 |
| `scripts/release/` | ready | 173 | 6 | 89 |
| `packages/i18n/src/meeting.ts` | ready | 87 | 8 | 97 |
| `infra/sandboxes/supervisor/src/readiness.ts` | ready | 59 | 2 | 97 |
| `packages/auth/src/token-storage.ts` | ready | 70 | 3 | 92 |
| `packages/adapter-kit/src/model-errors.ts` | ready | 155 | 8 | 89 |
| `packages/chat-ui/src/mermaid.ts` | ready | 123 | 3 | 94 |
| `packages/core/src/asks/` | ready | 160 | 9 | 93 |
| `packages/testkit/src/pin-secret-store.ts` | ready | 6 | 1 | 100 |
| `packages/auth/scripts/` | ready | 29 | 0 | 95 |
| `packages/logging/src/console-sink.ts` | caution | 45 | 1 | 91 |
| `apps/mobile/metro-resolver.js` | ready | 12 | 1 | 100 |
| `packages/adapters/src/providers/meeting-link/microsoft-teams/` | ready | 19 | 1 | 91 |
| `packages/adapters/src/providers/meeting-link/zoom/` | ready | 9 | 1 | 98 |
| `packages/i18n/src/thinking-level.ts` | ready | 11 | 1 | 93 |
| `packages/logging/src/axiom.ts` | caution | 85 | 2 | 100 |
| `packages/ui-web/src/group-avatar.tsx` | keep | 114 | 0 | 100 |
| `infra/sandboxes/supervisor/src/computer-image.ts` | ready | 122 | 1 | 81 |
| `packages/adapters/src/providers/web/fake/` | caution | 62 | 1 | 94 |
| `infra/sandboxes/supervisor/src/computer-control.ts` | ready | 78 | 2 | 96 |
| `packages/adapters/src/analytics/` | caution | 105 | 1 | 81 |
| `packages/adapters/src/index.ts` | ready | 332 | 0 | 100 |
| `packages/adapters/src/providers/partner-program/dub/` | caution | 65 | 1 | 92 |
| `packages/adapters/src/providers/voice/cartesia/` | caution | 121 | 1 | 96 |
| `packages/auth/src/plugin-submission-email.tsx` | keep | 95 | 0 | 100 |
| `packages/auth/src/social.ts` | ready | 212 | 7 | 96 |
| `packages/auth/src/welcome-email.tsx` | keep | 76 | 0 | 100 |
| `packages/chat-ui/src/table-utils.ts` | ready | 202 | 10 | 88 |
| `packages/contracts/src/index.ts` | ready | 96 | 0 | 100 |
| `packages/core/src/locale/` | ready | 123 | 9 | 98 |
| `packages/core/src/peers/` | ready | 257 | 8 | 80 |
| `packages/db/src/index.ts` | ready | 97 | 0 | 100 |
| `packages/i18n/src/computer-usage.ts` | ready | 82 | 6 | 100 |
| `packages/i18n/src/run-error.ts` | ready | 228 | 1 | 100 |
| `packages/i18n/src/vault.ts` | ready | 179 | 8 | 100 |
| `packages/page-kit/src/components.ts` | ready | 92 | 0 | 100 |
| `packages/page-kit/src/validate.ts` | ready | 314 | 1 | 72 |
| `packages/testkit/src/discard-bot-intro.ts` | caution | 84 | 2 | 91 |
| `packages/ui-web/src/model-settings-fields.tsx` | keep | 127 | 0 | 100 |
| `apps/api/src/messaging/intake/` | ready | 97 | 6 | 89 |
| `infra/updater/src/updater-logic.ts` | ready | 194 | 8 | 84 |
| `packages/auth/src/apple-client-secret.ts` | ready | 89 | 4 | 99 |
| `packages/core/src/pages/` | ready | 68 | 4 | 100 |
| `packages/i18n/src/user-error.ts` | ready | 73 | 4 | 100 |
| `packages/memory/src/index.ts` | caution | 163 | 1 | 85 |
| `packages/ui-web/src/copy-text.ts` | keep | 83 | 0 | 98 |
| `apps/mobile/lib/integrations/` | ready | 114 | 10 | 74 |
| `apps/mobile/plugins/` | ready | 403 | 7 | 88 |
| `infra/railway/` | ready | 41 | 0 | 97 |
| `infra/updater/src/schedule.ts` | ready | 45 | 2 | 96 |
| `packages/adapters/src/providers/voice/scripted/` | ready | 60 | 2 | 100 |
| `packages/chat-ui/src/markdown.native.tsx` | keep | 75 | 0 | 98 |
| `packages/core/src/billing/` | ready | 125 | 9 | 80 |
| `packages/logging/src/sentry.ts` | ready | 184 | 4 | 90 |
| `packages/logging/src/serialize-error.ts` | ready | 54 | 2 | 95 |
| `packages/page-kit/src/runtime.tsx` | keep | 160 | 0 | 88 |
| `packages/ui-web/src/app-mark-stack.tsx` | keep | 66 | 0 | 100 |
| `packages/ui-web/src/logo-avatar.tsx` | keep | 259 | 0 | 97 |
| `apps/web/src/lib/chat/` | ready | 220 | 20 | 79 |
| `packages/adapters/src/providers/computer/none/` | caution | 136 | 1 | 93 |
| `packages/adapters/src/providers/voice/elevenlabs/` | caution | 119 | 1 | 95 |
| `packages/adapters/src/providers/voice/openai/` | caution | 158 | 1 | 93 |
| `packages/chat-ui/src/use-compatible-model-discovery.ts` | keep | 54 | 0 | 100 |
| `packages/i18n/src/activity.ts` | ready | 56 | 4 | 100 |
| `packages/i18n/src/billing.ts` | ready | 54 | 5 | 100 |
| `packages/logging/src/hono.ts` | ready | 52 | 2 | 100 |
| `packages/logging/src/index.ts` | ready | 54 | 0 | 100 |
| `packages/logging/src/reported-errors.ts` | ready | 13 | 2 | 96 |
| `packages/page-kit/src/compile.ts` | ready | 30 | 3 | 93 |
| `apps/mobile/lib/cards/` | ready | 157 | 10 | 93 |
| `apps/www/src/docs-callouts.ts` | ready | 71 | 0 | 92 |
| `apps/www/src/docs-links.ts` | ready | 18 | 1 | 99 |
| `infra/sandboxes/supervisor/src/computer-locale.ts` | ready | 44 | 3 | 100 |
| `packages/adapters/src/cli-models/` | caution | 51 | 2 | 99 |
| `packages/adapters/src/ingress/` | ready | 47 | 3 | 100 |
| `packages/adapters/src/providers/media/openai/` | caution | 44 | 1 | 100 |
| `packages/adapters/src/providers/media/openrouter/` | caution | 161 | 1 | 91 |
| `packages/adapters/src/providers/meeting/emulator/` | caution | 47 | 1 | 99 |
| `packages/auth/src/organization-invitation-email.tsx` | keep | 44 | 0 | 100 |
| `packages/db/src/speech/` | ready | 157 | 4 | 92 |
| `packages/i18n/src/plugin-catalog.ts` | ready | 45 | 2 | 100 |
| `packages/logging/src/jobs.ts` | ready | 134 | 5 | 89 |
| `packages/testkit/src/model-emulator.ts` | caution | 199 | 1 | 89 |
| `packages/ui-tokens/src/index.ts` | ready | 435 | 9 | 93 |
| `packages/ui-web/src/bot-avatar.tsx` | keep | 377 | 0 | 93 |
| `apps/api/src/meetings/calendar/` | ready | 162 | 2 | 90 |
| `apps/api/src/rpc-errors.ts` | ready | 144 | 5 | 88 |
| `apps/mobile/lib/navigation/` | keep | 113 | 0 | 91 |
| `apps/worker/src/health.ts` | ready | 52 | 2 | 98 |
| `infra/sandboxes/supervisor/src/egress-probe.ts` | ready | 115 | 4 | 86 |
| `packages/adapters/src/providers/decision/typesafe/` | caution | 36 | 1 | 100 |
| `packages/adapters/src/providers/key/aws-kms/` | ready | 124 | 2 | 83 |
| `packages/adapters/src/providers/messaging/sendblue/` | ready | 271 | 3 | 89 |
| `packages/adapters/src/providers/voice/openrouter/` | caution | 195 | 1 | 86 |
| `packages/adapters/src/providers/web/keyless-http/` | ready | 261 | 4 | 61 |
| `packages/auth/src/email-copy/` | ready | 223 | 7 | 79 |
| `packages/auth/src/passkey.ts` | ready | 38 | 2 | 100 |
| `packages/auth/src/social-presentation.ts` | ready | 41 | 1 | 100 |
| `packages/contracts/src/routines/` | ready | 284 | 3 | 87 |
| `packages/logging/src/env.ts` | ready | 41 | 2 | 100 |
| `apps/api/src/router-test-support.ts` | ready | 32 | 4 | 100 |
| `apps/mobile/lib/preferences/` | ready | 101 | 11 | 80 |
| `apps/web/src/lib/billing/` | ready | 30 | 2 | 100 |
| `infra/sandboxes/supervisor/src/index.ts` | ready | 51 | 0 | 95 |
| `infra/sandboxes/supervisor/src/request-limits.ts` | ready | 32 | 3 | 100 |
| `packages/adapters/src/providers/email/resend/` | caution | 139 | 1 | 85 |
| `packages/adapters/src/providers/messaging/whatsapp/` | ready | 168 | 2 | 80 |
| `packages/auth/src/agent-import-email.tsx` | keep | 33 | 0 | 100 |
| `packages/auth/src/home-deletion-email.tsx` | keep | 34 | 0 | 100 |
| `packages/auth/src/model-connection-email.tsx` | keep | 33 | 0 | 100 |
| `packages/auth/src/referral-email.tsx` | keep | 31 | 0 | 100 |
| `packages/chat-ui/src/mermaid.web.ts` | keep | 125 | 0 | 87 |
| `packages/contracts/src/computers/` | ready | 283 | 6 | 87 |
| `packages/contracts/src/rpc/` | ready | 59 | 0 | 94 |
| `packages/contracts/src/runs/` | ready | 139 | 2 | 88 |
| `packages/logging/src/sink-guard.ts` | ready | 65 | 5 | 92 |
| `packages/testkit/src/model-connection-fixture.ts` | ready | 28 | 1 | 100 |
| `apps/api/src/router.ts` | caution | 230 | 2 | 85 |
| `apps/web/src/App.tsx` | keep | 397 | 0 | 86 |
| `apps/web/src/components/ai/` | keep | 157 | 0 | 87 |
| `apps/web/src/lib/routines/` | keep | 194 | 0 | 84 |
| `infra/sandboxes/supervisor/src/home-ownership.ts` | ready | 226 | 2 | 82 |
| `packages/adapter-kit/src/index.ts` | ready | 24 | 0 | 100 |
| `packages/adapters/src/providers/computer/wuying/wuying-screen/` | ready | 73 | 0 | 92 |
| `packages/adapters/src/providers/voice/macos/` | ready | 168 | 3 | 80 |
| `packages/adapters/src/server/` | ready | 222 | 8 | 82 |
| `packages/auth/src/breached-password.ts` | ready | 66 | 1 | 80 |
| `packages/chat-ui/src/hooks.ts` | keep | 25 | 0 | 100 |
| `packages/core/src/index.ts` | ready | 158 | 0 | 100 |
| `packages/core/src/messaging/` | ready | 300 | 20 | 74 |
| `packages/i18n/src/page-review.ts` | ready | 21 | 3 | 100 |
| `packages/logging/src/axiom-sink.ts` | caution | 36 | 1 | 97 |
| `packages/logging/src/event-loop.ts` | caution | 27 | 1 | 100 |
| `packages/logging/src/logger.ts` | caution | 124 | 3 | 79 |
| `packages/logging/src/monitoring.ts` | ready | 281 | 10 | 76 |
| `packages/page-kit/src/runtime-build.ts` | ready | 21 | 1 | 100 |
| `packages/page-kit/src/shadow.ts` | ready | 44 | 2 | 91 |
| `packages/testkit/src/infra/` | ready | 22 | 2 | 100 |
| `apps/mobile/lib/inbox/archived/` | keep | 102 | 0 | 80 |
| `apps/web/src/lib/` | keep | 262 | 0 | 82 |
| `apps/web/src/lib/bots/` | ready | 122 | 7 | 80 |
| `apps/www/scripts/` | ready | 67 | 0 | 96 |
| `infra/sandboxes/supervisor/src/context.ts` | ready | 70 | 2 | 87 |
| `packages/adapter-kit/src/adapter-context.ts` | caution | 15 | 1 | 100 |
| `packages/adapter-kit/src/background-jobs.ts` | ready | 478 | 42 | 83 |
| `packages/adapters/src/providers/cloud-agent/cursor/` | ready | 230 | 2 | 75 |
| `packages/adapters/src/providers/computer/e2b/` | caution | 136 | 2 | 83 |
| `packages/adapters/src/providers/voice/xai/` | caution | 155 | 1 | 81 |
| `packages/adapters/src/providers/web/keenable/` | caution | 232 | 2 | 73 |
| `packages/adapters/src/providers/web/parallel/` | caution | 280 | 2 | 69 |
| `packages/contracts/src/artifacts/` | ready | 445 | 7 | 81 |
| `packages/contracts/src/ids.ts` | ready | 37 | 0 | 94 |
| `packages/contracts/src/spaces/` | ready | 338 | 1 | 80 |
| `packages/contracts/src/testing/` | caution | 13 | 1 | 100 |
| `packages/i18n/src/model-provider.ts` | ready | 15 | 1 | 100 |
| `packages/i18n/src/search.ts` | ready | 16 | 1 | 100 |
| `packages/logging/src/best-effort.ts` | caution | 15 | 1 | 100 |
| `packages/logging/src/context.ts` | ready | 18 | 3 | 100 |
| `packages/logging/src/test-sink.ts` | caution | 13 | 1 | 100 |
| `packages/page-kit/src/guide.ts` | ready | 129 | 0 | 99 |
| `packages/ui-web/src/hooks/` | keep | 149 | 0 | 92 |
| `scripts/checks/` | blocked | 356 | 0 | 53 |
| `apps/desktop/src/preload/` | ready | 123 | 0 | 97 |
| `apps/mobile/lib/account/` | ready | 144 | 6 | 82 |
| `apps/mobile/lib/board/` | keep | 270 | 0 | 82 |
| `apps/web/src/lib/spaces/` | keep | 131 | 0 | 77 |
| `apps/web/src/pwa/` | ready | 187 | 5 | 73 |
| `apps/www/src/pages/docs/` | keep | 112 | 0 | 90 |
| `apps/www/src/structured-data.ts` | ready | 209 | 8 | 97 |
| `infra/sandboxes/supervisor/src/identity.ts` | ready | 70 | 6 | 88 |
| `packages/adapters/src/providers/email/smtp/` | caution | 190 | 1 | 77 |
| `packages/adapters/src/providers/memory/mnemoverse/` | ready | 381 | 9 | 78 |
| `packages/adapters/src/providers/voice/fish-audio/` | ready | 348 | 2 | 78 |
| `packages/adapters/src/runs/` | ready | 7 | 1 | 100 |
| `packages/logging/src/console-logger.ts` | ready | 7 | 1 | 100 |
| `packages/logging/src/pseudonym.ts` | ready | 8 | 2 | 100 |
| `packages/testkit/src/index.ts` | ready | 6 | 1 | 100 |
| `packages/ui-tokens/scripts/` | ready | 79 | 0 | 92 |
| `packages/ui-web/src/logo-avatar-body.tsx` | keep | 207 | 0 | 97 |
| `apps/desktop/src/main/ipc/` | ready | 178 | 2 | 80 |
| `apps/web/src/lib/preferences/` | keep | 241 | 0 | 78 |
| `apps/web/src/zod-config.ts` | ready | 2 | 0 | 100 |
| `apps/www/src/agent-content.ts` | ready | 146 | 3 | 89 |
| `apps/www/src/build-checks.ts` | ready | 66 | 1 | 93 |
| `apps/www/src/docs.ts` | ready | 94 | 1 | 96 |
| `packages/adapters/src/providers/messaging/telegram/` | ready | 237 | 3 | 73 |
| `packages/contracts/src/personal-calendar/` | ready | 165 | 1 | 94 |
| `packages/logging/src/types.ts` | ready | 54 | 0 | 86 |
| `packages/testkit/src/system-db.ts` | ready | 1 | 0 | 100 |
| `packages/ui-web/src/index.ts` | ready | 61 | 0 | 100 |
| `packages/ui-web/src/lib/` | ready | 38 | 1 | 91 |
| `apps/api/src/env.ts` | ready | 429 | 3 | 75 |
| `apps/mobile/lib/search/` | keep | 320 | 0 | 70 |
| `apps/www/middleware.ts` | ready | 54 | 0 | 99 |
| `apps/www/src/agent-index.ts` | ready | 87 | 3 | 93 |
| `apps/www/src/demo.ts` | ready | 305 | 0 | 93 |
| `infra/sandboxes/supervisor/src/locks.ts` | caution | 19 | 3 | 93 |
| `infra/updater/src/runtime-state.ts` | caution | 439 | 8 | 64 |
| `packages/adapters/src/webhooks/` | ready | 257 | 7 | 73 |
| `packages/chat-ui/src/icons.tsx` | keep | 55 | 0 | 100 |
| `packages/contracts/src/meetings/` | ready | 131 | 1 | 94 |
| `packages/logging/src/correlation.ts` | ready | 51 | 3 | 100 |
| `packages/logging/src/ids.ts` | ready | 35 | 6 | 93 |
| `packages/testkit/src/pin-test-env.ts` | ready | 93 | 0 | 83 |
| `apps/api/src/meetings/` | ready | 303 | 6 | 67 |
| `apps/api/src/voice/` | ready | 264 | 8 | 76 |
| `apps/web/src/pages/shell/meetings/` | keep | 562 | 0 | 75 |
| `apps/www/src/github.ts` | ready | 146 | 5 | 74 |
| `apps/www/src/pricing.ts` | ready | 211 | 0 | 88 |
| `packages/adapter-kit/src/paid-services.ts` | ready | 54 | 0 | 97 |
| `packages/adapter-kit/src/sandbox-errors.ts` | caution | 122 | 13 | 92 |
| `packages/adapters/src/providers/decision/openrouter/` | ready | 44 | 0 | 100 |
| `packages/adapters/src/runs/executor/` | caution | 191 | 1 | 75 |
| `packages/auth/src/email.tsx` | keep | 334 | 0 | 75 |
| `packages/auth/src/oidc.ts` | ready | 240 | 3 | 75 |
| `packages/contracts/src/billing/` | ready | 580 | 12 | 76 |
| `packages/db/src/messaging/` | ready | 317 | 7 | 69 |
| `apps/api/src/webhooks/` | ready | 587 | 9 | 71 |
| `apps/desktop/scripts/` | ready | 163 | 0 | 79 |
| `apps/mobile/lib/appearance/` | keep | 170 | 0 | 48 |
| `apps/web/src/lib/models/` | keep | 272 | 0 | 74 |
| `apps/web/src/main.tsx` | keep | 88 | 0 | 90 |
| `apps/www/src/brand.ts` | ready | 33 | 0 | 100 |
| `infra/sandboxes/supervisor/src/egress.ts` | ready | 71 | 2 | 92 |
| `infra/sandboxes/supervisor/src/networks.ts` | ready | 269 | 10 | 63 |
| `packages/adapter-kit/src/payments.ts` | caution | 130 | 2 | 88 |
| `packages/adapters/src/providers/messaging/photon/` | ready | 284 | 4 | 63 |
| `packages/adapters/src/providers/messaging/slack/` | ready | 230 | 3 | 72 |
| `packages/db/src/pages/` | ready | 98 | 8 | 89 |
| `apps/mobile/lib/inbox/sections/` | keep | 141 | 0 | 73 |
| `apps/mobile/lib/spaces/` | ready | 158 | 13 | 66 |
| `apps/web/src/components/bot-templates/` | keep | 416 | 0 | 72 |
| `apps/www/api/` | ready | 25 | 2 | 100 |
| `apps/www/src/pages/` | keep | 33 | 0 | 98 |
| `packages/adapter-kit/src/decisions.ts` | caution | 40 | 1 | 96 |
| `packages/adapter-kit/src/registry.ts` | ready | 36 | 1 | 99 |
| `packages/adapters/src/model-credits/` | ready | 271 | 9 | 70 |
| `packages/adapters/src/providers/object-storage/s3/` | ready | 266 | 4 | 65 |
| `packages/adapters/src/providers/paid-service/treg/` | caution | 313 | 1 | 61 |
| `packages/chat-ui/src/markdown-copy.tsx` | keep | 65 | 0 | 91 |
| `packages/chat-ui/src/markdown-link-prompt.tsx` | keep | 64 | 0 | 92 |
| `packages/contracts/src/skills/` | ready | 251 | 0 | 87 |
| `packages/ui-web/src/copy-text-fallback.tsx` | keep | 31 | 0 | 100 |
| `apps/api/src/index.ts` | ready | 61 | 0 | 89 |
| `apps/mobile/components/routines/` | keep | 510 | 0 | 69 |
| `apps/mobile/lib/billing/` | keep | 136 | 0 | 68 |
| `apps/web/public/` | ready | 19 | 0 | 100 |
| `apps/web/src/lib/computers/` | ready | 247 | 18 | 69 |
| `packages/adapter-kit/src/meeting-calendar.ts` | caution | 62 | 3 | 90 |
| `packages/adapters/src/providers/computer/local-vm/` | ready | 489 | 4 | 68 |
| `packages/adapters/src/providers/ingress/tailscale/` | caution | 113 | 1 | 85 |
| `packages/adapters/src/providers/memory/supermemory/` | ready | 573 | 11 | 67 |
| `packages/auth/src/social-callback-protection.ts` | ready | 62 | 1 | 89 |
| `packages/chat-ui/src/page-icon.ts` | ready | 18 | 0 | 100 |
| `packages/contracts/src/labs.ts` | ready | 23 | 4 | 100 |
| `packages/core/src/deployment/` | ready | 602 | 38 | 68 |
| `packages/core/src/meetings/` | ready | 17 | 1 | 100 |
| `packages/i18n/src/bot-removal.ts` | ready | 23 | 1 | 99 |
| `packages/logging/src/redaction.ts` | ready | 254 | 2 | 64 |
| `packages/testkit/src/lingui-core-macro.ts` | ready | 112 | 4 | 71 |
| `packages/ui-web/src/bot-avatar-activity.tsx` | keep | 39 | 0 | 95 |
| `packages/ui-web/src/section-heading.tsx` | keep | 30 | 0 | 98 |
| `apps/api/src/client-error-status.ts` | ready | 13 | 1 | 99 |
| `apps/api/src/routines/` | ready | 478 | 16 | 64 |
| `apps/mobile/lib/thread/scroll/` | keep | 568 | 0 | 68 |
| `apps/mobile/lib/vault/` | keep | 362 | 0 | 66 |
| `apps/web/src/lib/integrations/` | keep | 230 | 0 | 68 |
| `apps/web/src/lib/locale/` | ready | 208 | 12 | 69 |
| `apps/worker/src/health-check.ts` | ready | 9 | 0 | 100 |
| `apps/worker/src/index.ts` | ready | 348 | 0 | 81 |
| `apps/www/src/analytics.ts` | ready | 19 | 1 | 98 |
| `apps/www/src/sitemap.ts` | ready | 14 | 1 | 100 |
| `apps/www/src/support-chat.ts` | ready | 15 | 0 | 100 |
| `apps/www/www-port.mjs` | ready | 8 | 1 | 100 |
| `infra/sandboxes/supervisor/src/egress-report.ts` | ready | 25 | 0 | 96 |
| `infra/sandboxes/supervisor/src/exec.ts` | ready | 179 | 4 | 75 |
| `infra/sandboxes/supervisor/src/screens.ts` | ready | 211 | 3 | 80 |
| `packages/adapter-kit/src/billing-errors.ts` | caution | 28 | 4 | 97 |
| `packages/adapter-kit/src/cloud-agents.ts` | caution | 21 | 2 | 99 |
| `packages/adapter-kit/src/connector-errors.ts` | caution | 8 | 1 | 100 |
| `packages/adapter-kit/src/media-generation.ts` | caution | 30 | 1 | 96 |
| `packages/adapter-kit/src/messaging-installations.ts` | caution | 38 | 1 | 93 |
| `packages/adapter-kit/src/secret-errors.ts` | caution | 17 | 2 | 99 |
| `packages/adapter-kit/src/voice-errors.ts` | caution | 10 | 1 | 100 |
| `packages/adapters/src/personal-calendar/` | ready | 528 | 10 | 67 |
| `packages/adapters/src/providers/meeting-link/google-meet/` | ready | 9 | 1 | 100 |
| `packages/adapters/src/providers/object-storage/azure-blob/` | ready | 315 | 5 | 60 |
| `packages/adapters/src/providers/secret-store/infisical/` | caution | 397 | 1 | 61 |
| `packages/db/src/computers/` | ready | 433 | 21 | 66 |
| `packages/db/src/runs/` | ready | 500 | 20 | 68 |
| `packages/i18n/src/computer-preview.ts` | ready | 15 | 1 | 100 |
| `packages/i18n/src/identity-display.ts` | ready | 14 | 1 | 100 |
| `packages/testkit/src/plugin-marketplace-fixture.ts` | caution | 177 | 1 | 81 |
| `apps/mobile/lib/dialogs/` | ready | 29 | 2 | 94 |
| `apps/mobile/lib/models/` | ready | 182 | 14 | 67 |
| `apps/web/src/components/audit/` | keep | 143 | 0 | 78 |
| `apps/web/src/monitoring-bootstrap.ts` | ready | 5 | 0 | 100 |
| `apps/www/src/layouts/` | keep | 4 | 0 | 100 |
| `apps/www/src/marketing-content.stub.ts` | ready | 1 | 0 | 100 |
| `apps/www/src/marketing-site.ts` | ready | 35 | 0 | 92 |
| `apps/www/src/subscription-faq.ts` | ready | 5 | 0 | 100 |
| `packages/adapter-kit/src/analytics.ts` | ready | 10 | 0 | 99 |
| `packages/adapter-kit/src/email-errors.ts` | caution | 6 | 1 | 100 |
| `packages/adapter-kit/src/ingress.ts` | ready | 13 | 0 | 97 |
| `packages/adapter-kit/src/meetings.ts` | caution | 44 | 1 | 91 |
| `packages/adapter-kit/src/partner-program.ts` | ready | 15 | 0 | 98 |
| `packages/adapter-kit/src/personal-calendar.ts` | ready | 17 | 0 | 97 |
| `packages/adapters/src/providers/ingress/manual/` | caution | 14 | 1 | 97 |
| `packages/adapters/src/providers/messaging/teams/` | ready | 28 | 0 | 95 |
| `packages/chat-ui/src/enriched-markdown-test-stub.tsx` | keep | 4 | 0 | 100 |
| `packages/chat-ui/src/native-test-stubs.tsx` | keep | 4 | 0 | 100 |
| `packages/contracts/src/experiments.ts` | ready | 2 | 0 | 100 |
| `packages/logging/src/expected-failures.ts` | ready | 7 | 1 | 100 |
| `packages/testkit/src/lingui-react-macro.ts` | ready | 5 | 1 | 100 |
| `packages/ui-tokens/src/generate-css.ts` | ready | 4 | 0 | 100 |
| `apps/api/src/spaces/` | ready | 593 | 11 | 57 |
| `packages/adapters/src/messaging/intake/` | ready | 239 | 11 | 75 |
| `packages/adapters/src/models/credits/` | caution | 495 | 4 | 62 |
| `packages/adapters/src/providers/integration/pipedream/` | ready | 547 | 3 | 62 |
| `packages/adapters/src/providers/payment-wallet/link/` | ready | 545 | 4 | 62 |
| `packages/auth/src/account-export-token.ts` | ready | 26 | 2 | 93 |
| `packages/auth/src/account-security.ts` | ready | 134 | 3 | 80 |
| `packages/auth/src/directory.ts` | caution | 116 | 1 | 79 |
| `packages/auth/src/identity-confirmation.ts` | ready | 156 | 2 | 72 |
| `packages/db/src/models/` | ready | 673 | 22 | 71 |
| `scripts/checks/ratchets/` | caution | 782 | 16 | 24 |
| `apps/mobile/metro-transformer.js` | blocked | 7 | 0 | 96 |
| `apps/www/src/site.ts` | ready | 28 | 0 | 90 |
| `infra/sandboxes/computer/` | ready | 837 | 14 | 60 |
| `packages/adapters/src/email/` | ready | 433 | 7 | 50 |
| `packages/chat-ui/src/markdown-table.tsx` | keep | 596 | 0 | 75 |
| `packages/contracts/src/settings-scope.ts` | ready | 6 | 0 | 95 |
| `packages/core/src/account/` | caution | 472 | 29 | 50 |
| `packages/core/src/computers/` | ready | 425 | 15 | 54 |
| `apps/web/src/components/models/` | keep | 670 | 0 | 69 |
| `apps/api/src/app.ts` | caution | 937 | 1 | 67 |
| `apps/desktop/src/setup-renderer/` | ready | 467 | 0 | 66 |
| `apps/mobile/index.ts` | ready | 7 | 0 | 92 |
| `apps/mobile/lib/layout/` | keep | 230 | 0 | 56 |
| `apps/mobile/lib/routines/` | keep | 419 | 0 | 58 |
| `apps/web/src/lib/composer/` | keep | 505 | 0 | 54 |
| `apps/mobile/components/thread/header/` | keep | 560 | 0 | 53 |
| `apps/mobile/lib/settings/` | keep | 296 | 0 | 54 |
| `packages/adapter-kit/src/interfaces.ts` | ready | 573 | 0 | 71 |
| `packages/adapters/src/calls/` | ready | 599 | 12 | 55 |
| `packages/adapters/src/locks/` | ready | 30 | 2 | 84 |
| `packages/adapters/src/pages/` | ready | 325 | 4 | 69 |
| `packages/adapters/src/providers/voice/openai-compatible/` | caution | 564 | 7 | 46 |
| `apps/web/src/pages/onboarding/` | keep | 768 | 0 | 62 |
| `packages/auth/src/locales/` | ready | 952 | 0 | 79 |
| `scripts/exploratory-qa/` | blocked | 621 | 0 | 43 |
| `apps/api/src/cli/admin/` | ready | 604 | 8 | 61 |
| `apps/api/src/telemetry/` | caution | 754 | 11 | 47 |
| `apps/desktop/src/main/system/` | caution | 517 | 11 | 43 |
| `apps/mobile/lib/personal-calendar/` | keep | 431 | 0 | 46 |
| `packages/adapters/src/billing/` | ready | 741 | 11 | 58 |
| `packages/adapters/src/providers/memory/honcho/` | ready | 787 | 17 | 55 |
| `packages/testkit/src/computers/` | ready | 653 | 14 | 55 |
| `apps/desktop/src/main/setup/` | caution | 551 | 27 | 47 |
| `apps/desktop/src/main/updates/` | ready | 636 | 13 | 57 |
| `apps/mobile/lib/native/` | keep | 342 | 0 | 48 |
| `apps/web/src/pages/routines/routine-editor/` | keep | 748 | 0 | 60 |
| `packages/core/src/skills/` | caution | 725 | 22 | 36 |
| `packages/page-kit/src/kit/locales/` | ready | 1108 | 0 | 75 |
| `apps/api/src/meetings/media/` | ready | 834 | 10 | 55 |
| `apps/web/src/components/spaces/` | keep | 850 | 0 | 57 |
| `packages/adapters/src/providers/computer/fake/` | caution | 653 | 5 | 47 |
| `packages/adapters/src/voice/` | caution | 479 | 28 | 45 |
| `packages/chat-ui/src/markdown.ts` | keep | 509 | 0 | 24 |
| `packages/contracts/src/account/` | ready | 996 | 9 | 58 |
| `apps/mobile/lib/i18n/` | keep | 316 | 0 | 45 |
| `apps/web/src/components/settings/` | keep | 607 | 0 | 56 |
| `apps/web/src/lib/pages/` | keep | 480 | 0 | 41 |
| `apps/web/src/pages/` | keep | 1136 | 0 | 55 |
| `packages/adapters/src/runtime/pi/stream/` | caution | 506 | 8 | 33 |
| `packages/core/src/routines/` | caution | 718 | 38 | 41 |
| `packages/core/src/threads/` | ready | 892 | 20 | 54 |
| `packages/testkit/src/page-browser-bench/` | ready | 469 | 6 | 56 |
| `apps/web/src/pages/routines/` | keep | 784 | 0 | 54 |
| `infra/sandboxes/supervisor/src/computer-spec.ts` | caution | 700 | 41 | 45 |
| `packages/core/src/bots/` | caution | 1162 | 43 | 45 |
| `apps/mobile/components/computers/` | keep | 620 | 0 | 48 |
| `apps/mobile/lib/computers/` | keep | 607 | 0 | 47 |
| `infra/sandboxes/supervisor/src/supervisor-logic.ts` | caution | 694 | 41 | 47 |
| `infra/updater/src/index.ts` | ready | 896 | 4 | 51 |
| `packages/adapter-kit/src/types.ts` | caution | 1275 | 1 | 51 |
| `packages/chat-ui/src/markdown.web.tsx` | keep | 829 | 0 | 47 |
| `packages/contracts/src/threads/` | caution | 1154 | 15 | 50 |
| `packages/core/src/composer/` | caution | 1060 | 45 | 21 |
| `apps/api/src/email/` | caution | 750 | 16 | 41 |
| `packages/contracts/src/models/` | caution | 1105 | 39 | 46 |
| `apps/web/src/lib/auth/` | keep | 505 | 0 | 37 |
| `packages/adapters/src/providers/memory/serenity/` | caution | 961 | 18 | 40 |
| `apps/mobile/lib/pages/` | keep | 759 | 0 | 45 |
| `apps/mobile/lib/query/` | keep | 533 | 0 | 34 |
| `apps/web/src/components/` | keep | 644 | 0 | 46 |
| `apps/web/src/components/teach/` | keep | 806 | 0 | 46 |
| `infra/sandboxes/supervisor/src/routes.ts` | caution | 1122 | 0 | 46 |
| `packages/adapters/src/providers/computer/kubernetes/` | caution | 655 | 3 | 42 |
| `packages/adapters/src/providers/messaging/lark/` | caution | 641 | 8 | 44 |
| `packages/core/src/plot/` | caution | 925 | 6 | 40 |
| `packages/page-kit/src/kit/dataviz/` | keep | 1479 | 0 | 43 |
| `scripts/` | caution | 939 | 5 | 32 |
| `apps/mobile/components/messages/` | keep | 775 | 0 | 42 |
| `packages/adapters/src/models/endpoints/` | caution | 770 | 34 | 34 |
| `packages/contracts/src/clients/` | caution | 804 | 30 | 36 |
| `packages/adapters/src/providers/memory/hindsight/` | caution | 972 | 14 | 33 |
| `packages/auth/src/index.ts` | caution | 1006 | 4 | 41 |
| `apps/api/src/cli/` | caution | 1161 | 1 | 34 |
| `apps/api/src/models/` | caution | 1126 | 24 | 40 |
| `apps/desktop/src/main/` | caution | 1078 | 12 | 40 |
| `apps/web/src/components/call/` | keep | 773 | 0 | 36 |
| `packages/adapters/src/providers/computer/docker/` | caution | 817 | 2 | 36 |
| `packages/chat-ui/src/native/` | keep | 1258 | 0 | 40 |
| `packages/db/src/history/` | caution | 1088 | 11 | 29 |
| `apps/api/src/auth/` | caution | 896 | 26 | 35 |
| `apps/api/src/computers/` | caution | 1322 | 30 | 34 |
| `apps/desktop/src/main/auth/` | caution | 789 | 15 | 34 |
| `apps/mobile/components/calls/` | keep | 711 | 0 | 35 |
| `apps/mobile/lib/bots/` | keep | 651 | 0 | 35 |
| `packages/adapters/src/cloud-agents/` | caution | 964 | 16 | 35 |
| `packages/adapters/src/meetings/calendar/` | caution | 1258 | 8 | 34 |
| `packages/adapters/src/network/` | caution | 681 | 19 | 33 |
| `packages/adapters/src/providers/computer/instabox/` | caution | 834 | 6 | 33 |
| `packages/core/src/integrations/` | caution | 1208 | 60 | 34 |
| `apps/mobile/components/ui/` | keep | 840 | 0 | 35 |
| `apps/mobile/components/vault/` | keep | 1262 | 0 | 37 |
| `apps/web/src/lib/platform/` | keep | 788 | 0 | 34 |
| `apps/web/src/pages/auth/` | keep | 1286 | 0 | 35 |
| `packages/adapters/src/providers/computer/novita/` | caution | 780 | 11 | 28 |
| `packages/adapters/src/providers/meeting/recall/` | caution | 1235 | 8 | 31 |
| `packages/adapters/src/web/` | caution | 831 | 21 | 29 |
| `apps/api/src/calls/` | caution | 1009 | 27 | 31 |
| `apps/mobile/components/composer/` | keep | 1365 | 0 | 32 |
| `apps/web/src/lib/query/` | keep | 643 | 0 | 30 |
| `packages/core/src/avatars/` | caution | 1905 | 44 | 26 |
| `apps/web/src/components/account/` | keep | 1240 | 0 | 32 |
| `apps/mobile/lib/artifacts/` | caution | 561 | 24 | 16 |
| `apps/web/src/pages/integrations/` | keep | 1218 | 0 | 29 |
| `packages/adapters/src/meetings/` | caution | 1120 | 20 | 27 |
| `packages/adapters/src/messaging/team-chat/` | caution | 1358 | 14 | 28 |
| `packages/adapters/src/providers/computer/incus/` | caution | 946 | 8 | 25 |
| `apps/web/src/pages/shell/computers/` | keep | 1537 | 0 | 27 |
| `packages/adapters/src/memory/` | caution | 1075 | 29 | 21 |
| `packages/adapters/src/providers/computer/railway/` | caution | 764 | 2 | 22 |
| `apps/desktop/src/main/windows/` | caution | 1259 | 36 | 24 |
| `packages/adapters/src/tasks/` | caution | 1207 | 28 | 22 |
| `packages/core/src/node/` | caution | 1882 | 66 | 21 |
| `apps/mobile/lib/messages/` | keep | 975 | 0 | 17 |
| `packages/adapters/src/media/` | caution | 1212 | 18 | 21 |
| `packages/adapters/src/providers/billing/stripe/` | caution | 1637 | 11 | 17 |
| `packages/adapters/src/providers/cli-model/claude-code/` | caution | 1215 | 8 | 17 |
| `apps/api/src/http/` | caution | 859 | 32 | 10 |
| `apps/mobile/components/media/` | keep | 862 | 0 | 21 |
| `apps/mobile/components/settings/` | keep | 1106 | 0 | 22 |
| `apps/web/src/components/integrations/` | keep | 1371 | 0 | 22 |
| `packages/adapters/src/providers/cloud-agent/t3code/` | caution | 1375 | 4 | 18 |
| `packages/core/src/calls/` | caution | 1252 | 41 | 5 |
| `packages/db/src/account/` | caution | 1210 | 28 | 9 |
| `apps/web/src/components/billing/` | keep | 1458 | 0 | 19 |
| `apps/web/src/components/computers/` | keep | 1321 | 0 | 18 |
| `packages/adapters/src/notifications/` | caution | 1174 | 11 | 15 |
| `packages/db/src/bots/` | caution | 1584 | 25 | 13 |
| `apps/desktop/src/main/locales/` | caution | 3626 | 0 | 18 |
| `apps/mobile/components/native/` | keep | 1377 | 0 | 18 |
| `packages/adapters/src/providers/computer/boxd/` | caution | 1062 | 4 | 11 |
| `packages/contracts/src/integrations/` | caution | 1838 | 35 | 14 |
| `packages/core/src/agent-import/` | caution | 2718 | 56 | 0 |
| `apps/mobile/lib/notifications/` | keep | 754 | 0 | 15 |
| `packages/adapters/src/providers/computer/daytona/` | caution | 1232 | 8 | 12 |
| `packages/adapters/src/providers/computer/desktop/` | caution | 3518 | 50 | 0 |
| `packages/adapters/src/runtime/` | caution | 1604 | 15 | 0 |
| `packages/core/src/models/` | caution | 1722 | 58 | 0 |
| `packages/db/src/billing/` | caution | 1908 | 69 | 12 |
| `packages/testkit/src/flows/` | caution | 1543 | 20 | 9 |
| `apps/api/src/billing/` | caution | 1504 | 18 | 13 |
| `apps/mobile/components/models/` | keep | 1510 | 0 | 13 |
| `packages/adapters/src/browser/` | caution | 1242 | 17 | 10 |
| `packages/adapters/src/runtime/context/` | caution | 2468 | 46 | 0 |
| `packages/adapters/src/runtime/pi/usage/` | caution | 916 | 12 | 8 |
| `packages/adapters/src/storage/` | caution | 3388 | 60 | 0 |
| `packages/contracts/src/bots/` | caution | 1810 | 35 | 8 |
| `packages/db/src/encryption/` | caution | 1704 | 33 | 0 |
| `apps/mobile/components/cards/` | keep | 1955 | 0 | 10 |
| `apps/web/server/` | caution | 1761 | 40 | 5 |
| `apps/web/src/components/pages/` | keep | 2177 | 0 | 9 |
| `apps/www/src/components/` | keep | 1686 | 0 | 24 |
| `packages/adapters/src/computers/sandbox/` | caution | 3208 | 57 | 0 |
| `packages/adapters/src/integrations/` | caution | 4616 | 67 | 0 |
| `packages/adapters/src/providers/computer/wuying/` | caution | 1604 | 9 | 0 |
| `apps/api/src/account/` | caution | 3138 | 37 | 0 |
| `apps/mobile/lib/thread/send/` | keep | 1582 | 0 | 0 |
| `packages/adapters/src/approvals/` | caution | 2717 | 85 | 0 |
| `packages/adapters/src/computers/host/` | caution | 1794 | 20 | 0 |
| `packages/adapters/src/runtime/pi/` | caution | 3484 | 54 | 0 |
| `packages/adapters/src/secrets/` | caution | 2743 | 70 | 0 |
| `packages/testkit/src/apps/` | caution | 2047 | 17 | 0 |
| `packages/testkit/src/cli/` | caution | 3031 | 5 | 0 |
| `apps/desktop/src/main/this-computer/` | caution | 4047 | 83 | 0 |
| `apps/mobile/lib/platform/` | keep | 982 | 0 | 0 |
| `apps/web/src/lib/calls/` | keep | 1822 | 0 | 0 |
| `packages/adapters/src/mcp/` | caution | 6116 | 88 | 0 |
| `packages/adapters/src/messaging/` | caution | 3452 | 33 | 0 |
| `packages/adapters/src/providers/integration/composio/` | caution | 2468 | 30 | 0 |
| `packages/adapters/src/routines/` | caution | 2350 | 66 | 0 |
| `packages/adapters/src/runtime/pi/models/` | caution | 4191 | 79 | 0 |
| `packages/adapters/src/runtime/pi/tools/` | caution | 1592 | 27 | 0 |
| `packages/adapters/src/secrets/vault/` | caution | 2218 | 76 | 0 |
| `packages/core/src/runs/` | caution | 1478 | 71 | 2 |
| `packages/page-kit/src/kit/` | keep | 5073 | 0 | 0 |
| `packages/testkit/src/evals/` | caution | 6077 | 55 | 0 |
| `packages/testkit/src/performance/` | caution | 2419 | 26 | 0 |
| `packages/testkit/src/screenshots/` | caution | 3550 | 27 | 0 |
| `apps/api/src/bots/` | caution | 2548 | 32 | 0 |
| `apps/api/src/content/` | caution | 2211 | 39 | 0 |
| `apps/api/src/integrations/` | caution | 2741 | 38 | 0 |
| `apps/mobile/lib/api/` | keep | 2709 | 0 | 0 |
| `apps/mobile/lib/calls/` | keep | 1795 | 0 | 0 |
| `apps/mobile/lib/composer/` | keep | 1259 | 0 | 0 |
| `apps/mobile/lib/inbox/` | keep | 1873 | 0 | 0 |
| `packages/adapters/src/bots/` | caution | 3741 | 50 | 0 |
| `packages/adapters/src/computers/screens/` | caution | 2800 | 60 | 0 |
| `packages/adapters/src/payments/` | caution | 2289 | 39 | 0 |
| `packages/adapters/src/providers/computer/boat/` | caution | 3083 | 19 | 0 |
| `packages/adapters/src/runs/turn/` | caution | 3327 | 69 | 0 |
| `packages/adapters/src/runs/wakeups/` | caution | 2469 | 32 | 0 |
| `packages/adapters/src/tools/` | caution | 6166 | 76 | 0 |
| `packages/db/src/database/` | caution | 1604 | 49 | 0 |
| `apps/api/src/messaging/` | caution | 2095 | 20 | 0 |
| `apps/api/src/routes/` | caution | 8975 | 34 | 0 |
| `apps/api/src/threads/` | caution | 2527 | 32 | 0 |
| `apps/mobile/components/bots/` | keep | 2129 | 0 | 0 |
| `apps/mobile/lib/auth/` | keep | 1108 | 0 | 0 |
| `apps/mobile/lib/voice/` | caution | 1511 | 37 | 0 |
| `apps/web/src/components/vault/` | keep | 2255 | 0 | 0 |
| `apps/web/src/pages/plugins/` | keep | 2831 | 0 | 0 |
| `apps/web/src/pages/shell/chat/` | keep | 5422 | 0 | 0 |
| `apps/web/src/pages/shell/composer/` | keep | 3485 | 0 | 0 |
| `apps/web/src/pages/shell/sidebar/` | keep | 3266 | 0 | 0 |
| `packages/adapters/src/computers/` | caution | 4291 | 72 | 0 |
| `packages/adapters/src/models/` | caution | 3393 | 93 | 0 |
| `packages/adapters/src/providers/computer/createos/` | caution | 1683 | 4 | 0 |
| `packages/adapters/src/runs/assembly/` | caution | 5511 | 97 | 0 |
| `packages/adapters/src/runs/lifecycle/` | caution | 3795 | 89 | 0 |
| `packages/adapters/src/runs/tools/` | caution | 6756 | 40 | 0 |
| `packages/db/src/spaces/` | caution | 3545 | 110 | 0 |
| `packages/db/src/threads/` | caution | 3651 | 73 | 0 |
| `packages/testkit/src/evals/suites/` | caution | 5778 | 23 | 0 |
| `apps/mobile/app/` | keep | 10757 | 0 | 0 |
| `apps/mobile/app/(settings)/` | keep | 10383 | 0 | 0 |
| `apps/mobile/components/inbox/` | keep | 3928 | 0 | 0 |
| `apps/mobile/components/integrations/` | keep | 1665 | 0 | 0 |
| `apps/mobile/components/thread/` | keep | 4771 | 0 | 0 |
| `apps/mobile/lib/thread/` | keep | 2156 | 0 | 0 |
| `apps/web/src/components/messages/` | keep | 2149 | 0 | 0 |
| `apps/web/src/pages/model-settings/` | keep | 3297 | 0 | 0 |
| `apps/web/src/pages/settings/` | keep | 5633 | 0 | 0 |
| `apps/web/src/pages/shell/` | keep | 4220 | 0 | 0 |
| `apps/web/src/pages/shell/bots/` | keep | 3445 | 0 | 0 |
| `apps/web/src/pages/space/` | keep | 3463 | 0 | 0 |
| `packages/ui-web/src/components/ui/` | keep | 3753 | 0 | 0 |
| `apps/www/src/i18n/` | caution | 7971 | 12 | 0 |

138 of these units have no port on purpose (3 blocked, 135 kept in the original), so 425 units are left to port:

- `packages/ui-web/src/group-avatar.tsx`: keep, UI code: keep in the original language
- `packages/auth/src/plugin-submission-email.tsx`: keep, UI code: keep in the original language
- `packages/auth/src/welcome-email.tsx`: keep, UI code: keep in the original language
- `packages/ui-web/src/model-settings-fields.tsx`: keep, UI code: keep in the original language
- `packages/ui-web/src/copy-text.ts`: keep, UI code: keep in the original language
- `packages/chat-ui/src/markdown.native.tsx`: keep, UI code: keep in the original language
- `packages/page-kit/src/runtime.tsx`: keep, UI code: keep in the original language
- `packages/ui-web/src/app-mark-stack.tsx`: keep, UI code: keep in the original language
- `packages/ui-web/src/logo-avatar.tsx`: keep, UI code: keep in the original language
- `packages/chat-ui/src/use-compatible-model-discovery.ts`: keep, UI code: keep in the original language
- `packages/auth/src/organization-invitation-email.tsx`: keep, UI code: keep in the original language
- `packages/ui-web/src/bot-avatar.tsx`: keep, UI code: keep in the original language
- `apps/mobile/lib/navigation/`: keep, UI code: keep in the original language
- `packages/auth/src/agent-import-email.tsx`: keep, UI code: keep in the original language
- `packages/auth/src/home-deletion-email.tsx`: keep, UI code: keep in the original language
- `packages/auth/src/model-connection-email.tsx`: keep, UI code: keep in the original language
- `packages/auth/src/referral-email.tsx`: keep, UI code: keep in the original language
- `packages/chat-ui/src/mermaid.web.ts`: keep, UI code: keep in the original language
- `apps/web/src/App.tsx`: keep, UI code: keep in the original language
- `apps/web/src/components/ai/`: keep, UI code: keep in the original language
- `apps/web/src/lib/routines/`: keep, UI code: keep in the original language
- `packages/chat-ui/src/hooks.ts`: keep, UI code: keep in the original language
- `apps/mobile/lib/inbox/archived/`: keep, UI code: keep in the original language
- `apps/web/src/lib/`: keep, UI code: keep in the original language
- `packages/ui-web/src/hooks/`: keep, UI code: keep in the original language
- `scripts/checks/`: blocked, Uses dynamic code (eval, new Function or computed imports)
- `apps/mobile/lib/board/`: keep, UI code: keep in the original language
- `apps/web/src/lib/spaces/`: keep, UI code: keep in the original language
- `apps/www/src/pages/docs/`: keep, UI code: keep in the original language
- `packages/ui-web/src/logo-avatar-body.tsx`: keep, UI code: keep in the original language
- `apps/web/src/lib/preferences/`: keep, UI code: keep in the original language
- `apps/mobile/lib/search/`: keep, UI code: keep in the original language
- `packages/chat-ui/src/icons.tsx`: keep, UI code: keep in the original language
- `apps/web/src/pages/shell/meetings/`: keep, UI code: keep in the original language
- `packages/auth/src/email.tsx`: keep, UI code: keep in the original language
- `apps/mobile/lib/appearance/`: keep, UI code: keep in the original language
- `apps/web/src/lib/models/`: keep, UI code: keep in the original language
- `apps/web/src/main.tsx`: keep, UI code: keep in the original language
- `apps/mobile/lib/inbox/sections/`: keep, UI code: keep in the original language
- `apps/web/src/components/bot-templates/`: keep, UI code: keep in the original language
- `apps/www/src/pages/`: keep, UI code: keep in the original language
- `packages/chat-ui/src/markdown-copy.tsx`: keep, UI code: keep in the original language
- `packages/chat-ui/src/markdown-link-prompt.tsx`: keep, UI code: keep in the original language
- `packages/ui-web/src/copy-text-fallback.tsx`: keep, UI code: keep in the original language
- `apps/mobile/components/routines/`: keep, UI code: keep in the original language
- `apps/mobile/lib/billing/`: keep, UI code: keep in the original language
- `packages/ui-web/src/bot-avatar-activity.tsx`: keep, UI code: keep in the original language
- `packages/ui-web/src/section-heading.tsx`: keep, UI code: keep in the original language
- `apps/mobile/lib/thread/scroll/`: keep, UI code: keep in the original language
- `apps/mobile/lib/vault/`: keep, UI code: keep in the original language
- `apps/web/src/lib/integrations/`: keep, UI code: keep in the original language
- `apps/web/src/components/audit/`: keep, UI code: keep in the original language
- `apps/www/src/layouts/`: keep, UI code: keep in the original language
- `packages/chat-ui/src/enriched-markdown-test-stub.tsx`: keep, UI code: keep in the original language
- `packages/chat-ui/src/native-test-stubs.tsx`: keep, UI code: keep in the original language
- `apps/mobile/metro-transformer.js`: blocked, Uses dynamic code (eval, new Function or computed imports)
- `packages/chat-ui/src/markdown-table.tsx`: keep, UI code: keep in the original language
- `apps/web/src/components/models/`: keep, UI code: keep in the original language
- `apps/mobile/lib/layout/`: keep, UI code: keep in the original language
- `apps/mobile/lib/routines/`: keep, UI code: keep in the original language
- `apps/web/src/lib/composer/`: keep, UI code: keep in the original language
- `apps/mobile/components/thread/header/`: keep, UI code: keep in the original language
- `apps/mobile/lib/settings/`: keep, UI code: keep in the original language
- `apps/web/src/pages/onboarding/`: keep, UI code: keep in the original language
- `scripts/exploratory-qa/`: blocked, Uses dynamic code (eval, new Function or computed imports)
- `apps/mobile/lib/personal-calendar/`: keep, UI code: keep in the original language
- `apps/mobile/lib/native/`: keep, UI code: keep in the original language
- `apps/web/src/pages/routines/routine-editor/`: keep, UI code: keep in the original language
- `apps/web/src/components/spaces/`: keep, UI code: keep in the original language
- `packages/chat-ui/src/markdown.ts`: keep, UI code: keep in the original language
- `apps/mobile/lib/i18n/`: keep, UI code: keep in the original language
- `apps/web/src/components/settings/`: keep, UI code: keep in the original language
- `apps/web/src/lib/pages/`: keep, UI code: keep in the original language
- `apps/web/src/pages/`: keep, UI code: keep in the original language
- `apps/web/src/pages/routines/`: keep, UI code: keep in the original language
- `apps/mobile/components/computers/`: keep, UI code: keep in the original language
- `apps/mobile/lib/computers/`: keep, UI code: keep in the original language
- `packages/chat-ui/src/markdown.web.tsx`: keep, UI code: keep in the original language
- `apps/web/src/lib/auth/`: keep, UI code: keep in the original language
- `apps/mobile/lib/pages/`: keep, UI code: keep in the original language
- `apps/mobile/lib/query/`: keep, UI code: keep in the original language
- `apps/web/src/components/`: keep, UI code: keep in the original language
- `apps/web/src/components/teach/`: keep, UI code: keep in the original language
- `packages/page-kit/src/kit/dataviz/`: keep, UI code: keep in the original language
- `apps/mobile/components/messages/`: keep, UI code: keep in the original language
- `apps/web/src/components/call/`: keep, UI code: keep in the original language
- `packages/chat-ui/src/native/`: keep, UI code: keep in the original language
- `apps/mobile/components/calls/`: keep, UI code: keep in the original language
- `apps/mobile/lib/bots/`: keep, UI code: keep in the original language
- `apps/mobile/components/ui/`: keep, UI code: keep in the original language
- `apps/mobile/components/vault/`: keep, UI code: keep in the original language
- `apps/web/src/lib/platform/`: keep, UI code: keep in the original language
- `apps/web/src/pages/auth/`: keep, UI code: keep in the original language
- `apps/mobile/components/composer/`: keep, UI code: keep in the original language
- `apps/web/src/lib/query/`: keep, UI code: keep in the original language
- `apps/web/src/components/account/`: keep, UI code: keep in the original language
- `apps/web/src/pages/integrations/`: keep, UI code: keep in the original language
- `apps/web/src/pages/shell/computers/`: keep, UI code: keep in the original language
- `apps/mobile/lib/messages/`: keep, UI code: keep in the original language
- `apps/mobile/components/media/`: keep, UI code: keep in the original language
- `apps/mobile/components/settings/`: keep, UI code: keep in the original language
- `apps/web/src/components/integrations/`: keep, UI code: keep in the original language
- `apps/web/src/components/billing/`: keep, UI code: keep in the original language
- `apps/web/src/components/computers/`: keep, UI code: keep in the original language
- `apps/mobile/components/native/`: keep, UI code: keep in the original language
- `apps/mobile/lib/notifications/`: keep, UI code: keep in the original language
- `apps/mobile/components/models/`: keep, UI code: keep in the original language
- `apps/mobile/components/cards/`: keep, UI code: keep in the original language
- `apps/web/src/components/pages/`: keep, UI code: keep in the original language
- `apps/www/src/components/`: keep, UI code: keep in the original language
- `apps/mobile/lib/thread/send/`: keep, UI code: keep in the original language
- `apps/mobile/lib/platform/`: keep, UI code: keep in the original language
- `apps/web/src/lib/calls/`: keep, UI code: keep in the original language
- `packages/page-kit/src/kit/`: keep, UI code: keep in the original language
- `apps/mobile/lib/api/`: keep, UI code: keep in the original language
- `apps/mobile/lib/calls/`: keep, UI code: keep in the original language
- `apps/mobile/lib/composer/`: keep, UI code: keep in the original language
- `apps/mobile/lib/inbox/`: keep, UI code: keep in the original language
- `apps/mobile/components/bots/`: keep, UI code: keep in the original language
- `apps/mobile/lib/auth/`: keep, UI code: keep in the original language
- `apps/web/src/components/vault/`: keep, UI code: keep in the original language
- `apps/web/src/pages/plugins/`: keep, UI code: keep in the original language
- `apps/web/src/pages/shell/chat/`: keep, UI code: keep in the original language
- `apps/web/src/pages/shell/composer/`: keep, UI code: keep in the original language
- `apps/web/src/pages/shell/sidebar/`: keep, UI code: keep in the original language
- `apps/mobile/app/`: keep, UI code: keep in the original language
- `apps/mobile/app/(settings)/`: keep, UI code: keep in the original language
- `apps/mobile/components/inbox/`: keep, UI code: keep in the original language
- `apps/mobile/components/integrations/`: keep, UI code: keep in the original language
- `apps/mobile/components/thread/`: keep, UI code: keep in the original language
- `apps/mobile/lib/thread/`: keep, UI code: keep in the original language
- `apps/web/src/components/messages/`: keep, UI code: keep in the original language
- `apps/web/src/pages/model-settings/`: keep, UI code: keep in the original language
- `apps/web/src/pages/settings/`: keep, UI code: keep in the original language
- `apps/web/src/pages/shell/`: keep, UI code: keep in the original language
- `apps/web/src/pages/shell/bots/`: keep, UI code: keep in the original language
- `apps/web/src/pages/space/`: keep, UI code: keep in the original language
- `packages/ui-web/src/components/ui/`: keep, UI code: keep in the original language

Regenerate with `rust-anything map --write`. Commit this file: when the original changes upstream, the next map marks every port whose recording it outdated.
