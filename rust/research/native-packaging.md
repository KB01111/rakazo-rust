# Native packaging research

Read-only research completed on 2026-11-26. No repository files were changed during research.

## Recommendation

Use a **Rust-owned core with compatibility shells first**:

1. **Desktop:** keep Electron initially while porting orchestration, local-stack supervision, signing, and update verification into Rust. Target **Tauri v2** as the eventual Rust desktop shell only after the Node dependency and existing update formats are solved.
2. **Mobile:** keep the **Expo/React Native shell**. Add Rust through native modules/FFI. Do not replace it with a Rust-only mobile shell.
3. **Cutover:** preserve bundle/package IDs, signing identities, extension targets, release artifact names, update feeds, and local data layouts. Ship the shell migration as a compatibility release, not as a simultaneous runtime/update-format migration.

Repository baseline:

- Desktop is Electron 45/electron-builder 26/electron-updater 6, producing universal macOS DMG+ZIP, Windows NSIS, and Linux AppImage: `apps/desktop/package.json`.
- Release CI already enforces universal macOS signing/notarization, Azure-backed Windows Authenticode, and detached Linux update signatures: `.github/workflows/release-desktop.yml`.
- Mobile is Expo SDK 58 with EAS Build/Update, an Apple Watch app, widgets/Live Activities, App Intents, share extension, and notification service extension: `apps/mobile/app.json`, `apps/mobile/eas.json`, `apps/mobile/plugins/`.
- The local stack has two distinct implementations: Docker Compose and an Apple-silicon native-process path. Compose uses Postgres 18; the native path pins Postgres 16: `infra/compose/docker-compose.yml`, `apps/desktop/src/main/this-computer/native-stack.ts`.

## Shell comparison

### Keep Electron during the core port

**Recommended now.** It preserves:

- Node.js for the existing API/worker/web/migrate server bundle.
- Current `latest*.yml` update feeds and Squirrel.Mac/NSIS/AppImage behavior.
- Existing native modules, `safeStorage`, notifications, screen capture, menus, permission handling, and OS integration.
- Current universal-macOS and Authenticode pipelines.

Electron’s main process is explicitly a Node.js application lifecycle host, so Rust can own business logic while Electron remains the platform adapter: [Electron process model](https://www.electronjs.org/docs/latest/tutorial/process-model).

### Tauri v2 as the eventual desktop shell

**Recommended target, not first cutover.** Tauri provides a compiled Rust core, OS WebView rendering, native bundles, and `universal-apple-darwin` builds: [Tauri architecture](https://v2.tauri.app/concept/architecture/), [Tauri CLI](https://v2.tauri.app/reference/cli/).

Blocking compatibility work:

- Tauri does not provide Electron’s Node runtime.
- Its updater uses mandatory signatures and a different JSON/artifact contract. macOS updates are `.app.tar.gz`, not the current ZIP/Squirrel.Mac format: [Tauri updater](https://v2.tauri.app/plugin/updater/).
- Windows requires WebView2; Linux requires WebKitGTK and has distro/runtime constraints: [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), [Tauri AppImage](https://v2.tauri.app/distribute/appimage/).
- IPC must be capability-scoped. Remote user-selected servers and embedded computer-screen content must not receive local-system commands: [Tauri security model](https://v2.tauri.app/security/).

### Fully native AppKit/WinUI/GTK shells

**Not recommended for the first cutover.** They maximize native integration but require separate lifecycle, update, installer, signing, and web-content implementations on three desktop platforms. Use native islands only where the OS API requires them.

### Expo/React Native on mobile

**Keep.** A Rust-only shell would not eliminate WatchKit, WidgetKit, ActivityKit, App Intents, share, notification, CallKit/VoIP, Android service, or store-signing requirements, and would put EAS Update compatibility at risk.

---

## macOS packaging strategy

### Recommended artifact contract

- One universal `.app`: `arm64` + `x86_64`.
- DMG for installation.
- ZIP for updates.
- Preserve `dev.rakazo.desktop`, Developer ID team/identity, artifact naming, and `latest-mac.yml`.

Apple supports universal binaries by producing both slices and merging them with `lipo`: [Building a universal macOS binary](https://developer.apple.com/documentation/apple-silicon/building-a-universal-macos-binary).

Build separate Rust targets and merge them, or use Tauri’s `universal-apple-darwin` target. Keep one deployment target across Rust, Swift, C/C++, and native dependencies; the current speech helper and Electron baseline use macOS 12. Rust otherwise defaults to macOS 11 on ARM and 10.12 on x86: [Rust macOS targets](https://doc.rust-lang.org/rustc/platform-support/apple-darwin.html).

### Non-negotiable signing requirements

- Use a **Developer ID Application** certificate, hardened runtime, secure timestamp, notarization, and a stapled ticket.
- Sign nested code inside-out: frameworks, helpers, `.node` modules, Rust dylibs/staticlibs, and the universal Swift speech helper before signing the outer app: [Apple code-signing tasks](https://developer.apple.com/library/archive/documentation/Security/Conceptual/CodeSigningGuide/Procedures/Procedures.html).
- Notarization requires a valid Developer ID signature and hardened runtime: [Apple notarization](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution), [common notarization issues](https://developer.apple.com/documentation/security/resolving-common-notarization-issues).
- Staple the app ticket and retain Gatekeeper verification in CI: [Custom notarization workflow](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow).
- Keep the DMG signed; preferably notarize/staple it too when distributing the disk image.

### Entitlements and native islands

Preserve:

- `com.apple.security.device.audio-input` on the app and speech helper.
- JIT/library-validation exceptions while Electron or other JIT native modules remain.
- Microphone and speech-recognition usage descriptions.
- Optional passkey Associated Domains entitlement and embedded provisioning profile.
- Universal Swift dictation helper.
- OS keychain/`safeStorage`, screen-capture/accessibility APIs, notifications, and downloaded screen-driver executables.

Do not copy Tauri’s example App Sandbox entitlement into Rakazo. The current direct-distribution app is not sandboxed, and its local process/container model depends on that. Hardened Runtime is still required; use only necessary exceptions: [Apple hardened runtime](https://developer.apple.com/documentation/security/hardened-runtime).

If the VM runtime is ever rewritten directly against Virtualization.framework, `com.apple.security.virtualization` becomes mandatory. Keeping Apple’s `container` CLI as the runtime island avoids adding that entitlement to Rakazo itself: [Virtualization entitlement](https://developer.apple.com/documentation/virtualization/adding-the-virtualization-entitlement-to-your-project).

### Update compatibility

The current Electron setup requires ZIP even though DMG is the install target; otherwise `latest-mac.yml` cannot be produced: [electron-builder v26 auto-update](https://www.electron.build/v26/docs/features/auto-update/), [macOS configuration](https://www.electron.build/v26/docs/mac).

Tauri’s updater instead produces `.app.tar.gz` plus its own mandatory updater signature. Therefore:

- Do **not** point Tauri’s stock updater at the existing feed.
- Either keep `electron-updater` during an intermediate Node-sidecar phase, or implement a Rust compatibility updater that reads the existing YAML and installs the existing ZIP contract.
- A migration release can still be transparent to old Electron clients if the ZIP contains a correctly signed/notarized Tauri `.app` with the same bundle ID, version, and artifact name.

Preserve the current “move to Applications” behavior. Gatekeeper can run downloaded apps from a randomized read-only translocated path, which cannot be updated in place: [Packaging Mac software for distribution](https://developer.apple.com/documentation/xcode/packaging-mac-software-for-distribution).

---

## Windows packaging strategy

### Recommended artifact contract

- Keep x64 NSIS as the current shipping format.
- Preserve `Rakazo-Setup-<version>.exe`, `latest.yml`, application ID/AUMID, install scope, and update publisher.
- Prefer per-user installation for new installs unless a machine-wide service is genuinely required. Tauri also defaults to current-user NSIS installs: [Tauri Windows installer](https://v2.tauri.app/distribute/windows-installer/).

### Non-negotiable signing and identity requirements

- Authenticode-sign the installer, uninstaller, main EXE, DLLs, Rust sidecars, and downloaded native helpers.
- Use SHA-256 and RFC 3161 timestamping. Timestamping is required for signatures to remain valid after short-lived certificates expire: [Microsoft Authenticode timestamping](https://learn.microsoft.com/en-us/windows/win32/seccrypto/time-stamping-authenticode-signatures).
- Preserve the exact publisher subject used by the current Azure signing profile and `app-update.yml`.
- Verify downloaded updates with Windows trust verification, such as `WinVerifyTrust`, and compare the signer/publisher. A manifest SHA-512 alone is not an authenticity check: [WinVerifyTrust](https://learn.microsoft.com/en-us/windows/win32/api/wintrust/nf-wintrust-winverifytrust).
- Keep `win.verifyUpdateCodeSignature` behavior or its Rust equivalent. electron-builder documents publisher-bound update verification: [Windows configuration](https://www.electron.build/v26/docs/win).

Pin the existing NSIS upgrade GUID explicitly in any new installer. electron-builder derives it from `appId` when unspecified and warns that changing it breaks silent upgrades: [electron-builder NSIS](https://www.electron.build/v26/docs/nsis/). Do not assume Tauri derives the same GUID merely from the same identifier.

Preserve the Application User Model ID for notifications and taskbar identity.

### Reputation and runtime requirements

Sign every release with a consistent identity. EV certificates no longer bypass SmartScreen; reputation accumulates from publisher and file history: [Microsoft SmartScreen reputation](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation).

Smart App Control can block unknown unsigned binaries even when not downloaded through a browser: [Smart App Control](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/overview).

If moving to Tauri, preserve WebView2 installation/offline behavior. Its installer can embed an offline WebView2 installer: [Tauri Windows installer](https://v2.tauri.app/distribute/windows-installer/).

---

## Linux packaging strategy

### Recommended artifact contract

- Keep x64 AppImage.
- Preserve executable name `rakazo`, `latest-linux.yml`, `.blockmap`, and the existing detached `.AppImage.sig` scheme.
- Keep desktop/MIME metadata and AppImageLauncher-compatible integration.

### Non-negotiable update verification

Rakazo’s current Linux trust anchor is not the AppImage or the YAML checksum. It is an embedded Ed25519 public key verifying a detached signature over this exact canonical message:

```text
rakazo-linux-update-v1\n
<version>\n
<fileName>\n
<sha512Hex>\n
```

The implementation is in:

- `apps/desktop/src/main/updates/linux-update-signature.ts`
- `apps/desktop/scripts/sign-linux-update.ts`

A Rust updater must preserve:

- The exact message bytes and version/filename validation.
- The existing public key and key-rotation mechanism.
- `.sig` retrieval beside the official release asset.
- Fail-closed behavior: delete invalid updates; retain downloads when the signature server is merely unreachable.
- Verification before install, including cached downloads.

AppImage’s optional embedded GPG signature is not automatically validated by executing the file: [AppImage signatures](https://docs.appimage.org/packaging-guide/optional/signatures.html), [Tauri Linux signing](https://v2.tauri.app/distribute/sign/linux/).

Do not replace this with Tauri’s stock updater signature format without a migration release. Tauri requires its own updater signature and generates `.AppImage.sig`, but that is a different contract: [Tauri updater](https://v2.tauri.app/plugin/updater/).

### Runtime and packaging notes

AppImage update information can be embedded with `zsync`, but electron-builder uses its own updater scheme: [AppImage updates](https://docs.appimage.org/packaging-guide/optional/updates.html).

The repository currently uses electron-builder 26’s legacy FUSE2-era default. Consider the static `1.0.3` AppImage runtime to eliminate the FUSE2 dependency, but test both full and differential update paths before adopting it: [electron-builder AppImage](https://www.electron.build/v26/docs/appimage/).

Tauri’s Linux AppImage uses the system WebKitGTK stack; Ubuntu 22.04 and Debian 12 are documented baseline examples: [Tauri AppImage](https://v2.tauri.app/distribute/appimage/).

---

## iOS, Watch, widgets, and extensions

### Recommended packaging strategy

Keep the Expo/React Native containing app and EAS Build. Integrate Rust as native libraries, not as a replacement shell.

Preserve these identities and targets:

- Main app: `com.rakazo.app`
- Watch app: `com.rakazo.app.watchkitapp`
- Widgets/Live Activities: `com.rakazo.app.widgets`
- Share extension: `com.rakazo.app.expo-sharing-extension`
- Notification service: `com.rakazo.app.notifications`
- App Group: `group.com.rakazo.app`
- Associated Domains/passkeys, communication and time-sensitive notification entitlements, VoIP/audio/remote-notification background modes.

Each Apple extension is a separate signed binary embedded in the containing app: [App Extension Programming Guide](https://developer.apple.com/library/archive/documentation/General/Conceptual/ExtensibilityPG/index.html).

### Non-negotiable native islands

- **Watch app and WatchConnectivity relay:** native Swift/watchOS target with the correct companion bundle ID: [WKCompanionAppBundleIdentifier](https://developer.apple.com/documentation/bundleresources/information-property-list/wkcompanionappbundleidentifier).
- **Widgets and Live Activities:** WidgetKit/SwiftUI extension. Live Activity UI is built in the widget extension: [ActivityKit](https://developer.apple.com/documentation/activitykit), [Creating a widget extension](https://developer.apple.com/documentation/widgetkit/creating-a-widget-extension).
- **App Intents:** native Swift code. Rakazo currently compiles intents into the app target so Shortcuts can discover them: [App Intents](https://developer.apple.com/documentation/appintents).
- **Share extension:** native extension plus App Group and activation rules. Expo’s current implementation opens the main app and is documented as experimental: [Expo Sharing](https://docs.expo.dev/versions/latest/sdk/sharing/).
- **Notification service extension:** native `UNNotificationServiceExtension`; preserve `mutable-content` payload behavior and communication entitlement: [Apple notification service extension](https://developer.apple.com/documentation/usernotifications/modifying-content-in-newly-delivered-notifications).
- **CallKit/VoIP, audio, passkeys, notifications, secure storage:** native iOS capabilities and lifecycle.

Keep version/build numbers synchronized across the app and extensions, as the current config plugins do.

EAS’s CNG app-extension support is experimental but is what lets credentials be generated before prebuild. Preserve the `extra.eas.build.experimental.ios.appExtensions` declarations and config-plugin ordering: [Expo iOS app extensions](https://docs.expo.dev/build-reference/app-extensions/).

### Rust integration

- Package device and simulator Rust libraries separately in an XCFramework. Apple explicitly requires separate iOS and simulator static libraries: [Creating an XCFramework](https://developer.apple.com/documentation/xcode/creating-a-multi-platform-binary-framework-bundle).
- Link the Rust staticlib/framework into every app or extension target that needs it.
- Build a separate watchOS Rust target if Watch code uses Rust; do not reuse an iOS device binary.
- UniFFI can generate Swift/Kotlin bindings, but the extension entry points and lifecycle remain native: [UniFFI foreign-language bindings](https://mozilla.github.io/uniffi-rs/0.28/tutorial/foreign_language_bindings.html).
- Audit Rust and linked dependencies for Apple required-reason APIs and include privacy manifests where applicable: [Apple privacy manifests](https://developer.apple.com/documentation/bundleresources/privacy-manifest-files).

### EAS Update compatibility

Preserve:

- `production`, `preview`, and `diagnostic` channel mapping.
- Exact platform/runtime matching.
- Embedded-update fallback and anti-bricking behavior.
- Current `runtimeVersion: { policy: "appVersion" }` for existing binaries.

Expo Update only swaps JS, styling, images, and other non-native assets. Native code, native dependencies, permissions, and SDK changes require a new binary: [Expo Update introduction](https://docs.expo.dev/eas-update/introduction/), [runtime versions](https://docs.expo.dev/eas-update/runtime-versions/).

The current policy is safe only if **every native change also bumps `expo.version`**. `autoIncrement` changes build numbers, not the appVersion-derived runtime. Treat every Rust native-module or extension change as a new store release/runtime.

Channels are embedded in the native build, and updates must match platform and runtime exactly: [How Expo Update works](https://docs.expo.dev/eas-update/how-it-works/).

Expo end-to-end update signing is optional, plan-gated, and requires embedding the certificate in a new runtime/build. The repository currently has no update-signing certificate configured. Do not enable or rotate it mid-cutover without a new binary/runtime: [Expo Update code signing](https://docs.expo.dev/eas-update/code-signing/).

A self-hosted Expo Updates protocol server remains available if hosted update service independence is required: [Expo Updates protocol](https://docs.expo.dev/technical-specs/expo-updates-1/), [standalone service](https://docs.expo.dev/eas-update/standalone-service/).

---

## Android packaging strategy

### Recommended packaging strategy

Keep Expo/EAS Build and the React Native shell.

- Google Play: signed AAB.
- Direct distribution: signed APK.
- Preserve `com.rakazo.app`, Play App Signing enrollment, upload keystore, FCM configuration, and version-code management.

New Play apps must use AAB, and Play App Signing separates the upload key from the device-installed app-signing key: [Android App Bundle](https://developer.android.com/guide/app-bundle), [Android app signing](https://developer.android.com/studio/publish/app-signing), [Expo app credentials](https://docs.expo.dev/app-signing/app-credentials/).

### Non-negotiable native islands

Preserve the Kotlin notification/call services, FCM receivers, boot/background handling, share-intent filters, audio/voice modules, and manifest declarations.

Android 14+ requires an explicit foreground-service type and matching permission for each service: [Android foreground-service types](https://developer.android.com/develop/background-work/services/fgs/service-types). Play also requires declarations and user-perceptible, core-functionality use: [Google Play foreground-service policy](https://support.google.com/googleplay/android-developer/answer/9888379#fgs).

Notification channel IDs and behavior are persistent OS state; changing them is user-visible: [Android notification channels](https://developer.android.com/develop/ui/views/notifications/channels).

### Rust integration

- Build JNI libraries for each shipped ABI and place them under `lib/<abi>/`.
- Use `arm64-v8a` and `x86_64` filters if those remain the supported device set.
- Keep JNI registration, references, thread attachment, and exception handling in a small Kotlin/C++ boundary: [Android JNI tips](https://developer.android.com/training/articles/perf-jni), [Android ABIs](https://developer.android.com/ndk/guides/abis).
- Keep ProGuard/R8 keep rules for JNI-referenced classes and methods.

### OTA restriction

Native Rust `.so` files, dex, JAR, manifest changes, and service implementations must ship in the store binary. Google Play prohibits downloading executable code such as dex or `.so` outside Play’s update mechanism: [Google Play Device and Network Abuse policy](https://support.google.com/googleplay/android-developer/answer/9888379).

---

## Desktop local Postgres/Docker stack

### Preserve both stack paths

Do not collapse them during the shell migration:

- **Docker Compose path:** all desktop platforms, Postgres 18, API/worker/web/migrate/supervisor containers.
- **Native-process path:** Apple silicon + macOS 26 or later, Postgres 16 in Apple `container`, JS API/worker/web/migrate as host processes.

Postgres major versions cannot be exchanged by merely swapping binaries or data directories. Major upgrades require dump/restore, `pg_upgrade`, or replication: [PostgreSQL upgrading](https://www.postgresql.org/docs/current/upgrading.html). A Postgres major-version change must be a separate data migration, never a side effect of the Rust shell cutover.

### Hard dependency: Electron currently supplies Node

The native stack passes `process.execPath` as `nodeBinary` and launches the JS server bundle with `ELECTRON_RUN_AS_NODE=1`:

- `apps/desktop/src/main/main.ts`
- `apps/desktop/src/main/this-computer/native-stack.ts`

A Tauri shell has no Node runtime. Before removing Electron, either:

1. Port the local API/worker/web/migrate bundle to Rust, or
2. Ship a signed Node sidecar as an explicit native island.

Tauri supports external binaries with target-triple naming: [Tauri configuration](https://v2.tauri.app/reference/config/#externalbin). The sidecar must follow the same signing, notarization, Authenticode, update, and checksum rules as the app.

### Docker lifecycle and licensing constraints

- Docker Desktop is free only under specified personal, small-business, education, and noncommercial-open-source terms; larger professional/government use requires a paid subscription: [Docker Desktop license](https://docs.docker.com/subscription/desktop-license/).
- Keep Docker Engine/rootless and Apple `container` paths so Docker Desktop is not universally mandatory.
- Docker socket access is effectively root-equivalent. Keep it local to the supervisor/runtime adapter, never expose it to renderer or remote content, and never expose the daemon over unauthenticated TCP: [Docker Engine security](https://docs.docker.com/engine/security/), [protect daemon access](https://docs.docker.com/engine/security/protect-access/), [rootless mode](https://docs.docker.com/engine/security/rootless/).
- Windows should remain in Linux-container mode over WSL2. First-time WSL enablement can require administrator rights and hardware virtualization: [Docker Desktop Windows requirements](https://docs.docker.com/desktop/setup/install/windows-install/), [Microsoft WSL installation](https://learn.microsoft.com/en-us/windows/wsl/install).
- Apple `container` requires Apple silicon and macOS 26+, matching the current native-stack eligibility: [Apple container](https://github.com/apple/container).

### Data and process lifecycle requirements

Preserve:

- Loopback-only API/web/database ports and stack tokens.
- Data-directory ownership and bind-mount semantics.
- Named-volume persistence; never use `compose down -v` during ordinary updates: [Docker volumes](https://docs.docker.com/engine/storage/volumes/), [Compose down](https://docs.docker.com/reference/cli/docker/compose/down/).
- Atomic server/runtime installation using size/SHA-256 pins and completion markers.
- Graceful service shutdown. Postgres distinguishes smart, fast, and immediate shutdown; avoid SIGKILL: [PostgreSQL shutdown](https://www.postgresql.org/docs/current/server-shutdown.html).
- The current 50-minute worker drain window in Compose.
- Current quit semantics: Docker containers keep running when the app quits; native child processes stop with the app.
- Update sequencing: stop native child processes before replacing the app, but leave Docker containers and Postgres running unless the update explicitly migrates them.

---

## Staged cutover plan

1. **Freeze compatibility contracts.** Record bundle/package IDs, NSIS GUID/AUMID, signing identities, extension targets, update filenames/schemas, Linux canonical signature bytes, EAS runtimes/channels, stack data layouts, and Postgres majors.
2. **Port core behavior inside current shells.** Rust libraries/sidecars under Electron and Expo. No artifact or update-format changes.
3. **Build a desktop canary.** Tauri v2, same web UI as a JS island, same IDs and formats, plus either the Node sidecar or ported local server. Implement the existing YAML/ZIP/NSIS/AppImage update contract before enabling the canary feed.
4. **Test upgrades in both directions.** Existing Electron client → Rust shell; Rust shell → subsequent Rust update; failed signature; offline update; running Docker stack; running native stack; rollback; Postgres/data preservation.
5. **Flip the existing feed only after compatibility passes.** Do not mix Tauri JSON updater metadata with Electron YAML metadata under the same channel.
6. **Retire Electron/Node only after the local server and native API parity gates pass.** Mobile remains Expo throughout.

The non-negotiable rule is: **Rust may own the core, but it must not silently change platform identity, native extension boundaries, update trust anchors, OTA native compatibility, or local data/service lifecycle.**
