# Self-update validator Rust boundary

## Verdict

NO-GO. Keep `packages/core/src/deployment/self-update.ts` in TypeScript.

The file is pure and recordable, but it is cold code whose value is exact WHATWG JavaScript semantics on the argv-injection boundary. A Rust copy adds a second source of truth for a moving official-repository list and cannot be enabled without changing the updater.

## Runtime surface

Constants:

- `OFFICIAL_REPO_URL`
- `DEFAULT_UPDATE_REMOTE`
- `RESTART_SUPERVISOR_ENV`

Functions:

- `normalizeRepoUrl`
- `repoIdentity`
- `isOfficialRepoUrl`
- `normalizeUpdateBranch`
- `isGitCommit`
- `parseGitStatusPorcelain`
- `detectRestartSupervisor`
- `restartSupervisorAdvice`

No imports, no I/O, no time or randomness. Only `URL` and regular expressions.

## Callers

- `packages/core/src/deployment/compose-update.ts`: URL/branch/official checks.
- `infra/updater/src/index.ts`: constants, porcelain, commit, identity, restore branch.
- `infra/updater/src/runtime-state.ts`: stored commit validation.
- No production caller for the supervisor helpers; they are dead code today.

The validated branch reaches `git fetch <remote> <branch>` and `git checkout <branch>` without a `--` separator. The validator is the argv-injection defense.

## Exact behavior worth preserving

### Repository URL

- Trim; reject empty, > 400 UTF-16 units, any code point <= 0x20 or 0x7F, or a leading `-`.
- scp-like `user@host:path`; path needs at least two segments of `[A-Za-z0-9._-]+`; no `.`/`..`.
- Otherwise WHATWG `URL`; only `https:` and `ssh:`.
- Reject credentials except an `ssh:` username, query, hash, empty hostname.
- Normalize path segments; output the canonical URL.
- WHATWG consequences are contract: backslashes become slashes, `%2e%2e` resolves to `..` and is rejected, non-ASCII paths fail the segment check, leading BOM/NBSP are trimmed, ports are preserved when non-empty.

### Identity

- Re-normalize, then lowercase `host/path` and strip one trailing `.git`.
- Scheme, port, and userinfo are dropped.
- `https://github.com:8443/elie222/rakazo` and `ssh://git@github.com:22/elie222/rakazo` are both official.
- `github.com.` is not official.

This affects the update strategy: official remotes use published images, others build.

### Branch

- Trim; non-empty; <= 200 UTF-16 units.
- Reject controls, JS `\s`, and `~ ^ : ? * [ \`.
- Reject leading `-`, `..`, `@{`, exactly `@`, trailing `.`, leading/trailing `/`, `//`, a component starting `.`, a component ending `.lock`.
- `HEAD`, `+main`, `a./b`, high bytes, and `é` are accepted.
- JS `\s` accepts U+0085 and rejects U+FEFF mid-string; Rust `\s` does the opposite.

### Commit

`^[0-9a-f]{40}(?:[0-9a-f]{24})?$/i` after trim.

### Porcelain

- Split on `\n`, trim end, drop blanks, `slice(3).trim()`.
- Rename rows keep `old -> new`.
- Quoted paths keep quotes.
- Lines shorter than three characters are dropped.

### Supervisor

- Declared env wins, else `INVOCATION_ID` -> systemd, else `pm_id`/`PM2_HOME` -> pm2, else none.
- No production caller.

## Blockers

1. Folder-level unit only; `bridge` would also pull in `compose-update.ts` and `env-flag.ts`.
2. No performance case; wasm init exceeds the work.
3. WHATWG URL parity is not bounded by enumeration: IDNA/UTS46, percent-encoding, validation, and lone surrogates.
4. Unicode/UTF-16 divergence: JS `trim`, JS `\s`, and UTF-16 length.
5. Constants are not rebindable by `enable`; `isOfficialRepoUrl` embeds a moving list.
6. Dead supervisor helpers would be enshrined.
7. No CI job compiles unit crates.

## If overridden later

Port only `normalizeUpdateBranch`, `isGitCommit`, and `parseGitStatusPorcelain`. Keep URL parsing, identity, official detection, constants, and supervisor helpers in TypeScript. Use an explicit deny-set equal to JavaScript `\s` plus the git rules; implement UTF-16 length explicitly.

Required corpus: all `git check-ref-format` rules, injection attempts, controls, Unicode whitespace, BOM, U+0085, RTL marks, emoji length boundary, 39/40/41/63/64/65 hex, padded commits, CRLF/short/quoted/rename porcelain rows.

## Sources

- `packages/core/src/deployment/self-update.ts`
- `packages/core/src/deployment/self-update.test.ts`
- `packages/core/src/deployment/compose-update.ts`
- `packages/core/src/deployment/compose-update.test.ts`
- `infra/updater/src/index.ts`
- `infra/updater/src/runtime-state.ts`
- `packages/contracts/src/clients/server-updates.ts`
