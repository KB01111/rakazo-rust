## Bottom line

Use a **Rust-owned core with retained React, Expo, WebView, and platform-extension islands**. Do not make “pure Rust UI” the whole-app target: it cannot preserve the existing dynamic JSX, browser sandbox, PWA, media, and Apple/Android extension behavior.

Freeze the existing DB, RPC, auth, encrypted-value, and update formats. Rust should own domain logic, authorization, persistence compatibility, networking, and lifecycle policy; UI migration should not redesign those contracts.

## Recommendation by surface

### Web / PWA

**Recommend:** Rust API/worker/services plus the existing React web application. Keep the JavaScript service worker and browser islands for dynamic pages, MCP Apps, Mermaid, Observable Plot, sandboxed HTML, and noVNC.

- Leptos or Dioxus/WASM is reasonable for a future bounded Rust screen, not as a prerequisite for the migration.
- Slint is unsuitable for the general web app: its web renderer uses a WebGL `<canvas>`, not DOM/CSS, and its own documentation says screen-reader accessibility is unavailable.
- The PWA service worker must remain JavaScript: registration requires a script with a JavaScript MIME type and install/activate/fetch event handlers.

Sources:
https://slint.dev/latest/docs/slint/guide/platforms/web
https://developer.mozilla.org/en-US/docs/Web/API/ServiceWorkerContainer/register
https://book.leptos.dev/getting_started/index.html
https://dioxuslabs.com/learn/0.7/beyond/project_structure

### Electron desktop

**Recommend:** A Rust/Tauri-style shell with the existing React renderer is viable, but treat it as a separate parity-gated migration. Retain the current Chromium/Electron host as the fallback if system WebViews cannot prove equivalent behavior.

- Tauri’s Rust core owns windows, IPC, state, and native integration; HTML/JS runs in WebView processes.
- Windows uses WebView2/Chromium; macOS uses WKWebView; Linux uses WebKitGTK. That is not equivalent to the current single Chromium engine across platforms.
- Prove auth popups and origin checks, noVNC/WebCodecs, pointer lock, media capture, printing, downloads, keyboard/IME behavior, and sandboxed frames on every engine.
- **Updater compatibility is a hard gate.** The product currently uses `electron-updater`/`electron-builder` metadata such as `app-update.yml`, `latest.yml`, `latest-mac.yml`, `latest-linux.yml`, installer/blockmap artifacts, and a separate Linux Ed25519 sidecar signature. Tauri’s updater uses a different JSON/`.sig` scheme. A Rust shell needs a compatibility adapter or must retain the existing updater path; silently switching formats is not acceptable.

Sources:
https://v2.tauri.app/concept/process-model
https://tauri.app/reference/webview-versions/
https://www.electron.build/v26/docs/features/auto-update/
https://v2.tauri.app/plugin/updater

### Expo iOS / Android

**Recommend:** Keep Expo Router, React Native, Expo UI, and the existing Swift/Kotlin modules. Move shared domain, protocol, crypto, synchronization, and media-processing logic into Rust through a narrow FFI boundary such as UniFFI.

- Expo Modules explicitly supports Swift/Kotlin native modules and views; React Native’s New Architecture exposes native code through JSI/TurboModules/Fabric.
- Keep WebView islands for MCP Apps, generated pages, Mermaid, sandboxed HTML, and noVNC.
- Keep CallKit/PushKit/AVAudioSession and Android Telecom/foreground-service behavior in Swift/Kotlin. Rust can own transport and DSP, but not replace the system call UI or background-audio policy.
- A whole-screen Slint port is technically possible on iOS and Android, but it is custom-rendered rather than native UIKit/Compose. That conflicts with Rakazo’s native-first mobile direction and still requires browser/native islands.
- Dioxus mobile normally renders through the system WebView; its native WGPU renderer remains experimental. It is not a shortcut to pure-native Expo replacement.

Sources:
https://docs.expo.dev/modules/overview/
https://docs.expo.dev/modules/get-started/
https://reactnative.dev/architecture/landing-page
https://mozilla.github.io/uniffi-rs/latest/
https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/ios/
https://dioxuslabs.com/learn/0.7/guides/platforms/mobile
https://dioxuslabs.com/blog/release-070

### Watch, widgets, Live Activities, App Intents

**Recommend:** Retain platform-native extensions.

- **Apple:** SwiftUI + WidgetKit for widgets/complications/Live Activities, ActivityKit for lifecycle and push updates, App Intents for actions/controls, and a native watchOS app. Rust may supply serialized state or shared domain logic, but the extension UI remains SwiftUI.
- **Android:** Kotlin/Glance or `RemoteViews` for home-screen widgets; Wear OS Tiles use ProtoLayout and render in a separate system environment. Rust may produce state or bitmaps, not arbitrary native widget UI.
- Widget extensions are separate processes with constrained resources and system-managed rendering. Do not assume the main app process, React runtime, or a shared Rust runtime is available.

Sources:
https://developer.apple.com/documentation/widgetkit/developing-a-widgetkit-strategy
https://developer.apple.com/documentation/activitykit/displaying-live-data-with-live-activities
https://developer.apple.com/documentation/appintents
https://developer.apple.com/documentation/watchos-apps/building_a-watchos_app
https://developer.android.com/develop/ui/views/appwidgets
https://developer.android.com/training/wearables/tiles

## Comparison of the three strategies

- **Rust shell + existing React/Expo islands — recommended.** Lowest semantic and compatibility risk. Rust owns product behavior while browser and platform runtimes retain their specialized semantics. Cost: multiple UI runtimes and explicit bridges.
- **Progressive native Rust screens — use sparingly.** Viable for a stable setup screen, diagnostics, or a custom high-frequency renderer. Slint is the strongest conventional native candidate; egui fits desktop tools better than semantic-rich product screens. Every native screen needs its own accessibility, focus, IME, localization, and screenshot proof. Prefer embedding a Rust renderer inside an existing native view over replacing the screen.
- **Full native Rust UI — reject as the whole-app end state.** It still needs WebViews for JSX/MCP/noVNC and Swift/Kotlin for system extensions, so it does not achieve “pure Rust.” It adds the largest rewrite and parity risk while retaining most of the required islands anyway.

## Semantic and parity traps

1. **Dynamic JSX pages are executable React programs.** `packages/page-kit` accepts JSX, hooks, HTML/SVG, browser events, `Intl`/date behavior, error boundaries, and print layout. Translating saved source to RSX/Slint changes the stored format and semantics. Keep the React runtime in an isolated browser context.

2. **MCP Apps are HTML-in-sandboxed-iframe by specification.** Communication is JSON-RPC over `postMessage`, with CSP and host-controlled capabilities. Preserve the current narrower policy: the app may open links or offer composer text after a genuine gesture, but cannot call tools, read resources, update model context, or sample. Adopting a generic host SDK without reviewing capabilities would weaken behavior.

3. **Sandboxing cannot be replaced by a native renderer.** The current opaque-origin frames prevent cookie/storage/DOM access; message handlers must still validate `event.source`, and user activation must remain unforgeable. Native WebView bridges have different message semantics: web `postMessage` is structured data, while React Native WebView uses a string bridge. Never combine `allow-scripts` and `allow-same-origin` for same-origin untrusted content.

4. **Mermaid and Observable Plot are DOM-heavy JavaScript engines.** Mermaid v11 measures rendered text and fonts in the DOM and emits SVG; its strict mode and `secure` configuration prevent diagram-authored CSS/font/security changes. Observable Plot returns SVG/HTML figure elements and implements pointer interaction through the DOM. A Rust rewrite would be a new renderer, not behavioral parity.

5. **noVNC is a browser application, not just a framebuffer.** It uses ES modules, WebSockets/RFB, Canvas/WebCodecs, keyboard and clipboard translation, touch gestures, scaling, and connection-state reporting. Preserve the existing storage/WebCodecs shims and sandbox reporter. A native RFB client is a replacement product surface.

6. **Media and voice are platform APIs.** `getUserMedia` requires a secure context; MediaRecorder codec/container support varies; SpeechRecognition has limited browser availability. Mobile calls additionally require CallKit/PushKit/AVAudioSession or Android Telecom and foreground services. These cannot be made portable pure Rust without losing system integration.

7. **PWA lifecycle behavior matters.** Preserve cache naming, previous-shell retention, bypassing `/api`, `/rpc`, and `/novnc`, and activation on the last window’s navigation. A native offline shell is not equivalent.

8. **Screenshots alone are insufficient.** Native rewrites can match pixels while breaking roles/names/live regions, focus order, keyboard shortcuts, IME composition, text selection, RTL/bidi, dynamic type, reduced motion, safe areas, virtual-keyboard insets, scrolling, link handling, and printing. Require behavior and accessibility checks alongside screenshots.

Primary content/security sources:
https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx
https://html.spec.whatwg.org/multipage/iframe-embed-object.html#attr-iframe-sandbox
https://mermaid.js.org/config/usage
https://observablehq.com/plot/getting-started
https://novnc.com/info.html
https://developer.mozilla.org/en-US/docs/Web/API/MediaDevices/getUserMedia
https://developer.mozilla.org/en-US/docs/Web/API/SpeechRecognition
https://developer.apple.com/documentation/callkit/making-and-receiving-voip-calls
https://developer.android.com/develop/connectivity/telecom/voip-app/telecom

**Proof gate:** Any native Rust screen should ship only after the same behavioral fixtures and screenshots pass on its actual target engines and OS versions, including light/dark, RTL, large text, keyboard-only navigation, offline/update behavior, and the relevant browser/native islands. Otherwise, keep it as a React/Expo/WebView island.
