# Port rules

Behavior the port must keep exactly, learned from corrections. Every agent prompt rust-anything writes includes these rules. Edit them by hand, or add one with `rust-anything rules --add`.

- Preserve existing public HTTP, RPC, WebSocket, cookie, database, encrypted-value, archive, configuration, and update contracts exactly; normalize only nondeterministic timestamps and generated IDs.
- A Rust write island must own its whole database transaction and must never split domain writes or Graphile enqueueing across Node and Rust.
- Keep browser, WebView, JavaScript, and platform-native islands unless a Rust replacement passes the same behavioral, accessibility, locale, and screenshot gates.
- Match JavaScript UTF-16 string offsets, Unicode normalization, ordering, Date/Intl behavior, and error semantics where they are observable.
- Do not use unsafe, unwrap, expect, panic, or unimplemented on reachable error paths; use Err and mark only genuinely infallible states.
- Provider-specific code stays behind provider-neutral Rust interfaces and provider folders; shared contracts never branch on provider IDs.
- Use synthetic data only for tracked screenshots and conformance fixtures; never commit production or personal data.
