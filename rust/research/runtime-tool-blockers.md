# Read-only runtime boundary research

Scope: shipping product runtime only. No files were edited and no tests were run. Repository versions matter here: Pi `1.6.0`, MCP TypeScript SDK `1.32.2`, Sucrase `3.35.0`, Mermaid `11.17.2`, Observable Plot `0.6.19`.

## Bottom line

There is **no hard blocker to a Rust-owned product runtime**. There are hard blockers to replacing several ecosystems with pure Rust while preserving every feature:

- **Rust can own:** API/worker/database logic, authorization, tool policy, run/checkpoint state, MCP client protocol, voice-provider HTTP/WebSocket adapters, meeting-provider orchestration, transcript processing, asset serving, validation, and deterministic state machines.
- **Node sidecars are required initially for:** Pi’s `Agent`/`pi-ai` runtime and npm-published MCP servers. Embedded V8/QuickJS is not a parity substitute for Node built-ins, provider SDKs, npm resolution, native addons, and Node ABI behavior.
- **Browser/WebView islands are required for:** user-authored React pages, service workers, sandboxed HTML, Mermaid rendering, microphone capture, speech recognition, audio playback, and AudioWorklet.
- **Native islands remain necessary for:** mobile/desktop speech recognition, audio sessions, permissions, background calls, and hardware echo cancellation.

The viable target is therefore **Rust orchestration plus explicitly versioned JS/native islands**, not a pure-Rust rewrite of browser and npm semantics.

## Recommended boundaries

### 1. Pi agent runtime

**Verdict: keep Pi as a Node sidecar; port deterministic product logic into Rust incrementally.**

Repo evidence:

- `packages/adapters/src/runtime/pi/pi-runtime.ts`
- `packages/adapters/src/runtime/pi/stream/`
- `packages/adapters/src/runtime/pi/tools/`
- `packages/testkit/src/runtime/pi-offline.test.ts`
- `packages/testkit/src/runtime/pi-runtime-checkpoint.test.ts`

**Good Rust units**

- `AgentRuntime` request/event contracts.
- Model selection and capability policy.
- Context budgeting and history transformation.
- Tool authorization, budgets, idempotency, and result validation.
- Checkpoint serialization and restore validation.
- Usage/accounting and fallback bookkeeping.
- Session JSONL persistence.
- Event normalization and product-side continuation policy.

These should be separated from Pi’s execution engine rather than rewritten inside a Rust imitation of it.

**Why Pi itself should remain a sidecar**

Pi’s documented semantics are unusually specific:

- Parallel mode preflights calls sequentially, executes allowed calls concurrently, emits completion events in completion order, but persists tool-result messages in assistant source order.
- `Agent.subscribe()` listeners are awaited in registration order.
- `message_end` is a barrier before tool preflight.
- `finishTurn` runs before `turn_end`.
- Steering and follow-up queues have different polling and continuation behavior.
- Provider events can interleave text, thinking, and tool-call blocks; `partial` is shared live state, not an immutable snapshot.
- Truncated tool arguments may be salvage-parsed and must not execute.
- Pi `1.6.0` requires Node `>=22.19.0`; `pi-ai` includes many provider SDKs and OAuth implementations.

Primary sources:

- [Pi Agent README](https://github.com/earendil-works/pi/blob/main/packages/agent/README.md)
- [Pi agent loop source](https://raw.githubusercontent.com/earendil-works/pi/main/packages/agent/src/agent-loop.ts)
- [Pi Agent class source](https://raw.githubusercontent.com/earendil-works/pi/main/packages/agent/src/agent.ts)
- [Pi AI README](https://raw.githubusercontent.com/earendil-works/pi/main/packages/ai/README.md)
- [pi-agent-core 1.6.0 package metadata](https://registry.npmjs.org/@earendil-works/pi-agent-core/1.6.0)
- [pi-ai 1.6.0 package metadata](https://registry.npmjs.org/@earendil-works/pi-ai/1.6.0)

**Sidecar contract**

Use a dedicated, versioned IPC channel with `run`, `event`, `tool/execute`, `tool/result`, `abort`, and checkpoint operations. Rust should remain authoritative for tool permissions, secrets, persistence, and effects. The sidecar receives only scoped capabilities/credentials and must separate protocol output from logs.

**Parity tests and traps**

Reuse and extend:

- `pi-offline.test.ts`
- `pi-runtime-checkpoint.test.ts`
- `pi-runtime-fallback.test.ts`
- `pi-runtime-history-wire.test.ts`
- `pi-runtime-cancellation.test.ts`
- `pi-runtime-serialize.test.ts`

Required differential cases:

- Parallel completion order versus persisted result order.
- Abort before, during, and after tool execution.
- Length-truncated tool arguments: no effect, error result returned.
- Repeated or omitted provider tool-call IDs.
- Interleaved text/thinking/tool deltas.
- Empty and thinking-only responses.
- Steering arriving during `prepareNextTurnWithContext`.
- Awaited subscriber barriers.
- Resume with completed, failed, and unresolved parallel siblings.
- Provider failure after a completed tool: failover must not replay the effect.
- Mid-run OAuth refresh and account change.

Normalize only timestamps, durations, and generated IDs. Do not normalize event order, tool effects, error classes, or provider payload shape.

A major local trap already documented in `pi-runtime.ts`: an async generator’s `return()` queues behind a pending `next()`, so cancellation must abort the underlying work immediately.

---

### 2. npm stdio MCP

**Verdict: the MCP client can be Rust; npm package installation and npm-published JS servers still require npm/Node.**

**Viable Rust implementation**

The official Rust SDK, `rmcp`, already provides:

- Client-side child-process stdio transport.
- Streamable HTTP client.
- OAuth and elicitation features.
- Pluggable transports.
- Compatibility with the `2025-11-25` protocol while newer releases target `2026-07-28`.

Primary sources:

- [Official Rust MCP SDK](https://github.com/modelcontextprotocol/rust-sdk)
- [rmcp crate documentation](https://docs.rs/rmcp/latest/rmcp/)
- [MCP transports, 2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)
- [MCP lifecycle, 2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)
- [MCP elicitation](https://modelcontextprotocol.io/specification/2025-11-25/client/elicitation)
- [MCP security best practices](https://modelcontextprotocol.io/specification/2025-11-25/basic/security_best_practices)

Rust can own:

- JSON-RPC framing and request correlation.
- Child-process lifecycle and stderr draining.
- Capability/version negotiation.
- Tool/resource caching and invalidation.
- Schema validation, response limits, and redaction.
- OAuth token storage and refresh serialization.
- SSRF/redirect policy.
- Package-spec parsing, install locking, atomic publication, and bin-path authorization.

**Why npm remains a sidecar**

The product intentionally installs npm registry packages with `npm install --ignore-scripts`, then launches the declared bin directly. Reimplementing npm resolution, registry configuration, proxy/CA behavior, optional dependencies, platform selection, bin aliases, and native addons in Rust would be a separate product and would not preserve the existing ecosystem.

Relevant npm sources:

- [npm install](https://docs.npmjs.com/cli/v11/commands/npm-install/)
- [npm lifecycle scripts](https://docs.npmjs.com/cli/v10/using-npm/scripts/)

A Rust process can spawn the installed executable directly. If that executable is JavaScript, Node is still required. Native addons also make the Node major version part of the install cache key, as already implemented in `mcp-package-installer.ts`.

**Current SDK behavior to preserve**

- [StdioClientTransport source at the exact SDK commit](https://raw.githubusercontent.com/modelcontextprotocol/typescript-sdk/3b73021a0a2272c0c04c3917bcdb03398b3ec63f/src/client/stdio.ts)
- [stdio framing source](https://raw.githubusercontent.com/modelcontextprotocol/typescript-sdk/3b73021a0a2272c0c04c3917bcdb03398b3ec63f/src/shared/stdio.ts)
- [Streamable HTTP source](https://raw.githubusercontent.com/modelcontextprotocol/typescript-sdk/3b73021a0a2272c0c04c3917bcdb03398b3ec63f/src/client/streamableHttp.ts)
- [Legacy SSE source](https://raw.githubusercontent.com/modelcontextprotocol/typescript-sdk/3b73021a0a2272c0c04c3917bcdb03398b3ec63f/src/client/sse.ts)

Important gaps and traps:

- `rmcp`’s documented built-ins do not provide the deprecated HTTP+SSE transport. Preserve that through a custom Rust transport or retain the TS SDK sidecar for legacy SSE.
- Pin protocol negotiation deliberately. Do not let a newer Rust SDK silently switch product behavior to `2026-07-28`.
- A failed MCP handshake needs a fresh client/session; the current code already follows this SDK requirement.
- Stdio stdout is protocol-only; stderr may be verbose and is not necessarily an error.
- Never spawn through a shell. Preserve Windows `.cmd` handling and the SDK’s restricted default environment.
- `InstalledMcpBin` currently uses an in-memory `WeakSet`; that authority cannot cross a Rust/Node process boundary. Replace it with an authenticated capability/handle, not a serialized path accepted from configuration.
- Preserve the current form-only elicitation behavior. The product explicitly refuses URL-mode elicitation; adopting a newer capability accidentally would change the feature.

**Parity tests**

Reuse:

- `mcp-transport.test.ts`
- `mcp-transport-waits.test.ts`
- `mcp-package-installer.test.ts`
- `mcp-connector-launch.test.ts`
- `mcp-connector.test.ts`
- `mcp-oauth.test.ts`
- `mcp-elicitation.test.ts`
- `mcp-app.test.ts`

Add wire-level differential fixtures for:

- Split UTF-8 chunks, CRLF, multiple messages in one chunk, oversized lines.
- Early stderr, stderr floods, crash, stdin close, SIGTERM/SIGKILL escalation.
- Initialize/version/capability mismatch.
- String and numeric request IDs.
- Pagination, `tools/list_changed`, cancellation, progress, resources, images/audio, and structured content.
- Streamable HTTP `202`, JSON, SSE, session headers, `404` reinitialize, and `Last-Event-ID`.
- OAuth discovery, PKCE, dynamic registration, refresh races, issuer binding, and redirect denial.
- Concurrent installs, stale locks, interrupted staging, atomic rename, bin aliases, symlink escape, and Node-major cache keys.

MCP Apps remain browser islands: the official [MCP Apps overview](https://modelcontextprotocol.io/extensions/apps/overview) specifies sandboxed iframe rendering and `postMessage` communication.

---

### 3. User-authored JSX pages

**Verdict: Rust can compile and validate eventually; page execution must remain React in a browser/WebView.**

Repo evidence:

- `packages/page-kit/src/compile.ts`
- `packages/page-kit/src/validate.ts`
- `packages/page-kit/src/runtime.tsx`
- `packages/core/src/computers/artifact-sandbox.ts`
- `apps/web/e2e/pages/page-gallery.spec.ts`

**Rust candidates**

- Source storage/versioning and authorization.
- Byte limits and `page-sources` parsing.
- AST validation and diagnostics.
- JSX-to-classic-React compilation.
- CSP document construction.
- `postMessage` request validation, link schemes, copy/reply caps, and review-anchor validation.

Oxc officially supports a Rust transformer and classic JSX runtime:

- [Oxc transformer](https://oxc.rs/docs/guide/usage/transformer.html)
- [Oxc JSX transform](https://oxc.rs/docs/guide/usage/transformer/jsx.html)

However, replacing Sucrase `3.35.0` must first prove output and diagnostic parity. Sucrase’s `imports` transform performs CommonJS interop, and its classic JSX transform emits `React.createElement`:

- [Sucrase README](https://raw.githubusercontent.com/alangpierce/sucrase/main/README.md)

**Required browser island**

A page is arbitrary JavaScript using React hooks, effects, DOM APIs, layout, media, charts, MutationObserver, ResizeObserver, printing, and error boundaries. An embedded JS engine without React and a browser DOM cannot preserve this.

Primary sources:

- [React JSX](https://react.dev/learn/writing-markup-with-jsx)
- [Rules of Hooks](https://react.dev/reference/rules/rules-of-hooks)
- [createRoot](https://react.dev/reference/react-dom/client/createRoot)

**Parity tests and traps**

- Golden-compile the accepted page corpus and compare exact Sucrase output.
- Preserve syntax-error line/column behavior and source-byte limits.
- Cover default-export forms, import rewrites, fragments, Unicode, and `</script>` escaping.
- Browser-test every kit component, RTL, hooks/effects, resizing, charts, media, error boundaries, printing, duplicate review headings, and copy/link/reply messages.
- Keep hostile-page tests: remote images/fonts/network, forms, navigation, and script execution.
- `validate.ts` explicitly says it is **not a security boundary**. The sandbox is the boundary.
- Top-level hooks crash the viewer.
- A page component that shadows and recursively renders a kit component can loop forever.
- The viewer deliberately avoids `eval`/`Function`; do not “simplify” the inline-script loader into dynamic evaluation.

---

### 4. PWA service worker

**Verdict: browser JavaScript service worker is mandatory. Rust may generate assets and policy, not replace the runtime.**

Repo evidence:

- `apps/web/src/pwa/service-worker.ts`
- `apps/web/src/pwa/service-worker.test.ts`
- `apps/web/server/pwa-plugin.ts`

The service worker is an event-driven browser worker with `install`, `activate`, `fetch`, and `message` events. Its state is not persisted across termination/restart. `waitUntil` extends event lifetime, and `respondWith` supplies the browser’s fetch response.

Primary sources:

- [ServiceWorkerGlobalScope](https://developer.mozilla.org/en-US/docs/Web/API/ServiceWorkerGlobalScope)
- [ExtendableEvent.waitUntil](https://developer.mozilla.org/en-US/docs/Web/API/ExtendableEvent/waitUntil)
- [FetchEvent.respondWith](https://developer.mozilla.org/en-US/docs/Web/API/FetchEvent/respondWith)
- [Service Worker API](https://developer.mozilla.org/en-US/docs/Web/API/Service_Worker_API)

Rust/WASM could implement a pure cache-policy function behind JS glue, but CacheStorage, Request/Response, clients, registration, and lifecycle still belong to the browser. That adds complexity without removing the JS island.

**Parity tests**

Reuse all cases in `service-worker.test.ts`, then add real-browser tests for:

- Cold install and failed precache.
- Offline navigation and online network-first navigation.
- Theme network-first behavior and previous-build fallback.
- Lazy assets versus SPA HTML fallback.
- Old tabs using the previous bundle.
- Waiting-worker takeover with one versus multiple windows.
- Three-second takeover timeout.
- Worker termination and bare-state restart.
- `/api`, `/rpc`, `/novnc`, auth callbacks, and cross-origin bypasses.

Traps:

- `waitUntil` must initially be called synchronously during the event callback.
- `respondWith` must be called immediately with a Response or Promise.
- Do not keep authoritative in-memory state in the worker.
- Preserve secure-context requirements and the product’s decision not to register in Electron.
- Preserve current-plus-newest-previous cache compatibility during updates.

---

### 5. Dynamic sandboxed HTML

**Verdict: browser iframe/CSP/postMessage island is mandatory; Rust can own transport and host-side message authorization.**

Repo evidence:

- `apps/web/src/components/messages/SandboxedHtmlViewer.tsx`
- `apps/web/public/html-viewer.html`
- `apps/web/src/components/messages/SandboxedHtmlViewer.test.tsx`
- `packages/core/src/computers/artifact-sandbox.ts`

The current design uses a network-loaded shell containing a nested `srcdoc` iframe with `sandbox="allow-scripts"`, no `allow-same-origin`, and restrictive CSP. This gives the document an opaque origin and prevents access to app cookies, storage, and DOM.

Primary sources:

- [HTML iframe/srcdoc/sandbox specification](https://html.spec.whatwg.org/multipage/iframe-embed-object.html)
- [Content Security Policy Level 3](https://www.w3.org/TR/CSP3/)
- [Window.postMessage](https://developer.mozilla.org/en-US/docs/Web/API/Window/postMessage)
- [Navigator.userActivation](https://developer.mozilla.org/en-US/docs/Web/API/Navigator/userActivation)

Rust can own artifact bytes, viewer-shell serving, CSP constants, message schemas, URL opening, clipboard authorization, and gesture-policy enforcement. It cannot execute arbitrary HTML/JS with browser-equivalent isolation.

**Parity tests and traps**

- Inline scripts must run; remote scripts, fonts, images, forms, top navigation, and network calls must not.
- Embedded data/blob images and media must still work.
- Preserve the separate network shell: a `srcdoc` frame directly in the app would inherit the app CSP and block the preview’s inline scripts.
- Never add `allow-same-origin`.
- `postMessage("*")` is unavoidable for opaque origins, so verify `event.source` and rebuild accepted payloads.
- Page code can forge ordinary messages. Only the guard’s nonce plus real user activation can authorize copy/link/reply actions.
- Preserve stale, forged, repeated, and inactive gesture tests.
- CSP is defense-in-depth, not an HTML sanitizer.

---

### 6. Mermaid and Observable Plot

**Verdict: retain the exact JS renderers initially. Rust owns validation, limits, caching, sanitization, and artifacts.**

#### Mermaid

Repo evidence:

- `packages/chat-ui/src/mermaid.web.ts`
- `packages/chat-ui/src/mermaid.security.test.ts`
- `packages/chat-ui/src/mermaid.web.test.ts`

Mermaid `11.17.2` is a large JavaScript/DOM renderer. It uses global configuration, DOM measurement, D3, DOMPurify, CSS generation, fonts, and lazy diagram loading. Those are poor candidates for a first Rust port.

Primary sources:

- [Mermaid 11.17.2 usage docs](https://raw.githubusercontent.com/mermaid-js/mermaid/mermaid%4011.17.2/packages/mermaid/src/docs/config/usage.md)
- [Mermaid 11.17.2 API source](https://raw.githubusercontent.com/mermaid-js/mermaid/mermaid%4011.17.2/packages/mermaid/src/mermaidAPI.ts)
- [Mermaid 11.17.2 config source](https://raw.githubusercontent.com/mermaid-js/mermaid/mermaid%4011.17.2/packages/mermaid/src/config.ts)
- [Mermaid package metadata](https://registry.npmjs.org/mermaid/11.17.2)

Rust can own:

- Fence detection and source limits.
- Theme/config serialization.
- Render queue/cache keys and LRU policy.
- Timeout policy.
- SVG output validation/sanitization.
- Static asset delivery.

Preserve:

- `securityLevel: "strict"`.
- The `secure` key list blocking hostile `%%{init}%%` directives.
- `htmlLabels: false`.
- One render at a time because Mermaid config is global.
- Fifteen-second timeout, queue advancement, no caching of timeouts, and retry after failed chunk load.

Tests should include all supported diagram families, light/dark golden screenshots with pinned fonts, hostile directives, invalid syntax fallback, and hung parse/render.

#### Observable Plot

Repo evidence:

- `packages/core/src/plot/plot-spec.ts`
- `packages/adapters/src/tools/plot-tool.ts`
- `packages/adapters/src/tools/plot-tool.test.ts`

Plot’s own server-side instructions require JSDOM and `document`, followed by SVG serialization and rasterization:

- [Plot 0.6.19 getting-started source](https://raw.githubusercontent.com/observablehq/plot/1cc03956dbf752a7c6838a2c059ce86d5bd1263b/docs/getting-started.md)
- [Plot 0.6.19 renderer source](https://raw.githubusercontent.com/observablehq/plot/1cc03956dbf752a7c6838a2c059ce86d5bd1263b/src/plot.js)
- [Plot package metadata](https://registry.npmjs.org/@observablehq/plot/0.6.19)

Keep Node + JSDOM + sharp as the first sidecar. Rust can immediately own:

- Declarative spec validation.
- Mark/transform allowlists.
- Data and generated-geometry limits.
- CSV/JSON parsing and normalization.
- SVG link/CSS sanitization.
- Catalog and artifact handling.

Later candidates include Rust SVG sanitization and rasterization. `resvg` is viable for static SVG, but explicitly does not support scripting, events, or animation and has different font rendering:

- [resvg](https://github.com/linebender/resvg)
- [resvg crate documentation](https://docs.rs/resvg/latest/resvg/)

Parity must use:

- Every catalog example verbatim.
- Transforms, facets, scales, sparse rows, numeric strings, and time zones.
- Joined emoji and grapheme-width tests.
- Resolved `href`, `xlink:href`, and remote CSS `url()` checks.
- Canonical SVG comparison plus pinned-font/TZ pixel diffs for PNG.
- Opaque white-background verification.

Traps:

- Plot may return an SVG or an HTML `<figure>`; titles and HTML legends cannot be rasterized directly.
- D3 scale/interval behavior and JavaScript number/date semantics are observable.
- `Intl.Segmenter` and font metrics affect legend wrapping.
- Replacing sharp/libvips with resvg is not automatically pixel-identical.

---

### 7. Browser media, voice, and meetings

**Verdict: server-side voice and meeting logic is highly portable to Rust. Device capture, speech, and playback remain browser/native islands.**

#### Browser media and voice

Repo evidence:

- `apps/web/src/lib/calls/dictation.ts`
- `apps/web/src/lib/calls/tts.ts`
- `apps/web/src/lib/calls/call-session.ts`
- `apps/api/src/calls/voice.ts`
- `packages/adapters/src/voice/`
- `apps/mobile/lib/calls/`
- `apps/mobile/modules/rakazo-voice-chat/ios/RakazoVoiceChatModule.swift`

Rust can own:

- Provider-neutral speech/transcription HTTP and WebSocket clients.
- Multipart uploads, MIME selection, response caps, and deadlines.
- Consent, accounting, credential refresh, and error classification.
- PCM/WAV conversion and server-side VAD.
- Call state, barge-in policy, transcript deduplication, streaming sentence selection, and hang-up state.
- Text-to-speech feed orchestration.

Browser/native islands must own:

- `getUserMedia`, permissions, device selection, and track lifecycle.
- `MediaRecorder` and browser-specific MIME/chunk behavior.
- `AudioContext`, decode/playback, output routing, and autoplay.
- `AudioWorklet`.
- `SpeechRecognition`/`SpeechSynthesis` or OS recognizers.
- Hardware AEC, audio-session category, interruptions, and background execution.

Primary sources:

- [getUserMedia](https://developer.mozilla.org/en-US/docs/Web/API/MediaDevices/getUserMedia)
- [MediaRecorder](https://developer.mozilla.org/en-US/docs/Web/API/MediaRecorder)
- [AudioContext](https://developer.mozilla.org/en-US/docs/Web/API/AudioContext)
- [AudioWorkletProcessor](https://developer.mozilla.org/en-US/docs/Web/API/AudioWorkletProcessor)
- [Web Speech API guide](https://developer.mozilla.org/en-US/docs/Web/API/Web_Speech_API/Using_the_Web_Speech_API)
- [Media Capture and Streams specification](https://www.w3.org/TR/mediacapture-streams/)
- [Web Audio specification](https://www.w3.org/TR/webaudio/)

Critical traps:

- A `getUserMedia` permission promise may never settle if the user ignores it.
- Web Speech may be remote, on-device, unavailable, or restart constantly on mobile; Electron may expose the API without a usable service.
- Autoplay and transient user activation affect playback and privileged actions.
- AudioWorklet `process()` runs in 128-frame render quanta on the audio rendering thread; it cannot await.
- Browser sample rates, AEC, latency, and device changes are not portable.
- Preserve echo guards, late-grant cancellation, barge-in, stale transcript suppression, and consent refusal behavior.

#### Meetings

Repo evidence:

- `packages/adapters/src/providers/meeting/recall/recall-meeting.ts`
- `packages/adapters/src/meetings/meeting-service.ts`
- `apps/api/src/meetings/media/meeting-page.ts`
- `apps/web/e2e/meetings/meeting-media.spec.ts`

Most meeting functionality is ordinary server-side orchestration and can be Rust:

- Meeting URL parsing and platform capabilities.
- Provider join/find/get/leave APIs.
- Admission leases, durable backup jobs, retries, and state reduction.
- Webhook HMAC verification.
- Transcript creation, polling, bounded download, schema validation, diarization, sorting, and artifact creation.
- Recording deletion and cleanup.
- Signed media-page URL generation.
- PCM/VAD and live-voice backend.

The optional branded live-voice page remains a browser island because it uses `getUserMedia`, `AudioContext`, `AudioWorkletNode`, `decodeAudioData`, and `AudioBufferSourceNode`.

Primary sources:

- [Recall transcription FAQ](https://docs.recall.ai/docs/transcription-faq)
- [Recall Create Bot API](https://docs.recall.ai/reference/bot_create)
- [Recall Create Transcript API](https://docs.recall.ai/reference/recording_create_transcript_create)

Meeting parity tests should cover:

- Lost create response followed by `find`: never create a second bot.
- Out-of-order and duplicate webhooks.
- Leave refusal during shutdown, including `cannot_command_completed_bot`.
- Transcript deadline and failed transcription.
- Eight-MB download bound and approved download origins.
- Null/unknown speakers and stable timestamp sorting.
- Participant `2147483647` mapped to the bot’s own name.
- Idempotent recording cleanup.
- Fragment-based media grant: never sent in HTTP requests, reauthenticate after reload.
- Sixteen-kilohertz mono PCM, clipping, little-endian encoding, pre-roll, silence detection, queued utterances, playback interruption, and revocation.

## Staged migration recommendation

1. **Freeze sidecar contracts and versions.** Pin Pi, MCP negotiation, Sucrase, Mermaid, Plot, fonts, and browser support.
2. **Put a Rust front door around product orchestration.** Keep Node/browser/native islands behind narrow IPC/HTTP/WebView interfaces.
3. **Port deterministic units first:** contracts, validation, state reducers, tool policy, checkpoints, MCP stdio/process management, voice/meeting adapters.
4. **Record original behavior, diff Rust, then shadow.** Normalize only genuinely nondeterministic fields.
5. **Gate each boundary with its native test medium:** wire traces for Pi/MCP, exact compile output for JSX, real-browser tests for PWA/sandbox/media, and structural plus pixel tests for diagrams.
6. **Do not attempt a “pure Rust lift” for browser APIs, React execution, service workers, npm servers, or hardware media.** The correct end state is Rust-owned runtime with stable islands.

## Research limitation

Context7 was unavailable because its configured API key was rejected. The findings above use official documentation, specifications, npm metadata, and upstream source directly. Recall’s API reference later rate-limited requests; its transcription FAQ and repository behavior were verified.
