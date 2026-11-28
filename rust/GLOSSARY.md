# Rust Migration Glossary

| Original term | Meaning | Rust name or boundary |
| --- | --- | --- |
| Space | Tenant and collaboration boundary used by authorization and RLS. | `Space`, `space_id` |
| Bot | Automated actor owned by a Space with configuration, tools, and runtime state. | `Bot`, `bot_id` |
| Thread | Durable conversation/event stream for a user or bot interaction. | `Thread`, `thread_id` |
| Run | One execution of a bot turn, including wakeup, recovery, cancellation, and checkpoint state. | `Run`, `run_id` |
| Turn | Model/tool interaction inside a run. | `Turn`, `turn_id` |
| Checkpoint | Durable serialized runtime state used to resume a run. | `Checkpoint` |
| Adapter | Provider-neutral capability boundary implemented by a provider-specific adapter. | `Adapter` trait/module |
| Provider | Optional external implementation of an adapter capability. | Opaque provider ID plus isolated provider module |
| Computer | User device, local computer, or sandboxed computer available to a bot. | `Computer`, `computer_id` |
| Artifact | Stored file or generated output, optionally encrypted and sandboxed. | `Artifact`, `artifact_id` |
| Page | User-authored JSX/React page executed in a browser sandbox. | `Page` metadata; React browser island |
| MCP | Model Context Protocol server/client used for tools, resources, and apps. | `McpClient`; npm/Node sidecar where required |
| MCP App | HTML/JavaScript UI rendered in a sandboxed iframe. | Browser island |
| RLS | PostgreSQL row-level security enforcing Space/user context. | `RlsContext` on the active connection/transaction |
| Sealed value | Encrypted or wrapped persisted value with a versioned format. | `SealedValue` |
| Content ciphertext | `rkz1:` AES-256-GCM text value bound to its table, column, row, owner, and Space. | `content-crypto` crate; TypeScript remains authoritative |
| Space key wrap | A 32-byte data key sealed under a master key, bound to the Space id and key version. | `WrappedKey` in `rust/units/content-crypto` |
| Front door | Rust-owned process entry point that routes to Rust or the original fallback. | `rust/app` |
| Edge | Transport-only HTTP/1.1 proxy in front of the API, behind Caddy. | `rust/edge`, binary `rakazo-edge` |
| Route mode | Per-route switch between proxying, shadowing, canarying, and Rust ownership. Wave 0 implements only `off`. | `RouteMode` |
| Tunnel | A dedicated upgraded connection whose bytes are copied in both directions without parsing. | `copy_bidirectional` in `rust/edge/src/upgrade.rs` |
| Topology preview | A production-shaped Compose or preview run used to prove cookies, SSE, exports, and device upgrades before traffic moves. | `docker-compose.topology.yml` edge service |
| Island | Retained browser, WebView, JavaScript, or native subsystem behind a narrow boundary. | `*Island` adapter |
| Sidecar | Separate process hosting a temporary compatibility implementation. | `*Sidecar` adapter |
| Unit | Smallest independently recorded, ported, benchmarked, and gated behavior. | Crate under `rust/` |
| Recording | Captured original inputs/outputs or wire behavior used as the parity oracle. | `cases.jsonl` or `rust/app-cases/` |
| Replay | Running a build against recorded cases and comparing behavior. | `app_replay` or unit `diff` |
| Fallback | Routing an unported case or route to the original implementation. | Per-unit/per-route kill switch |
| Gate | Definition of done for a port, including formatting, lint, tests, build, API, and recorded parity. | `rust-anything gate` |
| Shadow | Running original and Rust side by side without changing public behavior. | Shadow module or route mode |
| Lift | Removing fallback and bindings after zero fallback and all gates pass. | `rust-anything app lift` |
