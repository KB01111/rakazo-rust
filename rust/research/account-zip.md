# Account ZIP and archive port

## Verdict

NO-GO for the Wave 2 “Archives and account import/export” unit as one standalone Rust crate.

CONDITIONAL GO for a narrow native `account-zip` container crate only after a native bridge preserves error identity, bidirectional Node/Rust corpora pass, archive equality is defined, and benchmarks show no caller regression. Keep import/export orchestration, Zod/JSON contracts, Prisma, encryption, storage, and OS containment in TypeScript.

Correction: the account exporter does not emit ZIP64. `fflate` writes 32-bit records and the export cap is just under 4 GiB. The import reader is the strict ZIP64-capable side.

## Scope map

| File | Role |
| --- | --- |
| `apps/api/src/account/account-export.ts` | Export orchestration and streaming ZIP writer |
| `apps/api/src/account/account-zip-reader.ts` | Strict random-access ZIP64-capable parser and inflater |
| `apps/api/src/account/account-import.ts` | Upload spool, per-entry spill, sink ordering, import, rollback |
| `packages/contracts/src/account/account-export.ts` | Paths, manifest, 16 record schemas, limits |
| `packages/db/src/account/account-export.ts` | Reads and decrypts account rows |
| `packages/adapters/src/storage/workspace-archive.ts` | Gzipped POSIX tar reader |
| `packages/adapters/src/computers/sandbox/exec-computer.ts` | Uncompressed tar over sandbox exec |
| `packages/adapters/src/storage/home-archive.ts` | Custom `RKZH\x01` archive |
| `packages/core/src/agent-import/archive.ts` | Browser Hermes ZIP / OpenClaw tar.gz reader |

## Account ZIP

Local-header order:

1. `manifest.json`
2. `spaces/<spaceId>/records.jsonl`
3. `spaces/<spaceId>/artifacts/<artifactId>`
4. `spaces/<spaceId>/homes/<botId>/<path>`
5. optional `spaces/<spaceId>/executables.json`

Manifest:

```json
{
  "format": "rakazo-account-export",
  "version": 1,
  "exportedAt": "<ISO>",
  "user": { "name": "...", "email": "...", "timezone": null },
  "spaces": [{ "id": "...", "name": "...", "createdAt": "<ISO>" }]
}
```

Records are 16 discriminated JSONL types: bot section, bot, chat group, thread, message, page, page version, artifact, memory document, memory revision, routine, scratchpad item, agent skill, board, ticket, ticket comment. Forward references are allowed for parent bots and later artifacts.

Writer:

- DEFLATE level 6, signed 16-byte data descriptors, UTF-8 name flag.
- No ZIP64.
- Cap `2**32 - 64 MiB`.
- Home files over 8 MiB skipped; unreadable artifacts skipped with a warning.
- Decrypted content only. Credentials, integrations, runs, billing, computers, share links excluded.

Reader:

- Supports EOCD, ZIP64 EOCD/locator/extra fields, data descriptors, ZIP64 descriptors.
- Stored and deflate only.
- Rejects encrypted entries, multi-disk, unsupported methods, truncation, overlap, local/central disagreement, CRC and size mismatch.
- 100,000 entries, 16 MiB central directory, 64 KiB sliding window.
- Entries sorted by local-header offset, not central-directory order.
- Practical accepted descriptor form is signed 16-byte (and signed 20-byte ZIP64); unsigned 12-byte at EOF is rejected because it probes 16 bytes.

Import limits:

- body 4 GiB, total inflated 16 GiB, manifest 1 MiB, executables 64 MiB, record line 64 MiB, home file 8 MiB, artifact upload limit.
- Spools upload and each entry into exclusive `0600` temp files.
- Enforces manifest/records before artifacts/homes, executables after marked files, duplicate detection.
- New IDs; recursively rewrites exact ID strings and `(page:<id>)` links; settles running helper blocks.
- Rollback deletes created spaces, artifacts, temp homes.

## Other archive formats

Workspace:

- ExecComputer uses uncompressed POSIX PAX tar.
- Boat uses gzipped PAX tar (`gzip -1`), hard links copied, symlinks omitted.
- `readWorkspaceArchive` skips directories, symlinks, devices and global headers; rejects hard links.
- Absolute tar names are kept inside the workspace by stripping `/`; `..` rejected.
- Decompressed budget includes skipped entries.

Home archive `RKZH\x01`: custom uncompressed archive, later sealed with content crypto. Not account ZIP, not workspace tar.

Agent import: browser Hermes ZIP (stored/deflate, no ZIP64, encrypted/nested skipped) and OpenClaw `.tar.gz` (ustar/pax/GNU long names, manifest, assets). Limits: 256 MiB archive, 50k entries, 1 MiB file, 8 MiB read, 512 MiB inflated, 200:1 ratio.

## Path rules differ by format

- Account import: strict allowlist, no backslash, NUL, empty, `.`, `..`, absolute; unknown layout rejected.
- Workspace tar: backslash to slash, leading slash stripped, `..` rejected.
- Home archive: strict relative, max 4096 bytes path, 255 per segment, `O_EXCL`/`O_NOFOLLOW`.
- Agent import: reject absolute, drive letters, backslash, NUL, `..`.

Do not unify these into one helper.

## Encryption

The account ZIP is plaintext. Export reads through the decrypting Prisma client. The reader rejects encrypted entries. Import re-encrypts through stores. Object-backed homes are sealed separately with `sealArtifact`.

## Error contracts

- `ZipFormatError`: `The file is not a readable Rakazo export.`; mapped to generic import error.
- `AccountImportError`: status 400/413; messages for unexpected file, out-of-order, missing record, too large, newer version.
- Route: 401, 415, 413, 503 storage outage, 500 unexpected.
- Export: 410 expired, `cache-control: no-store`, `application/zip`, filename `rakazo-export-YYYY-MM-DD.zip`.
- Workspace `WorkspaceTooLargeError` code `WORKSPACE_TOO_LARGE`.
- Workspace parser messages for corrupt, truncated, hard link, unsupported extension, missing name, late read, trailing data.
- Home archive messages for magic, unsupported entry, UTF-8 path, path policy, duplicate, trailing, truncation, shrink.
- Agent import reasons `unreadable` / `too_large`.

## Narrow recommended crate

Native N-API, not Wasm:

```text
rust/units/account-zip
  parse_zip_archive(reader: Read + Seek, limits) -> Vec<ZipEntry>
  inflate_entry(reader, entry, on_data, on_flush) -> Result
  optional write_zip(entries, sink, options)
```

Return raw name bytes and flags; decode names in TypeScript. Preserve CRC, size, final-block and flush checks. Optional writer emits signed descriptors, UTF-8 flag, method 8, no ZIP64, 32-bit sizes.

Stays TypeScript: spool/spill, sink ordering, manifest/JSONL/Zod, ID remap, DB, stores, rollback, export route, encryption, workspace tar, home archive, agent import.

Bridge `apps/api/src/account/account-zip-bridge.ts` reconstructs `ZipFormatError`/`AccountImportError` identity and keeps the TypeScript reader behind a kill switch.

## Why not Wasm

`parseZipArchive` takes a `FileHandle` and supports archives up to 4 GiB. Wasm cannot access the file or hold it in memory. A CLI sidecar adds latency and cleanup complexity. N-API is the production boundary but introduces a new bridge pattern requiring review.

## Required corpus

- Node export to Rust read: manifest, records, artifacts, homes, executables, empty space, zero-byte, nested ZIP as opaque bytes.
- Rust writer to Node reader/import: content, order, new IDs, artifact bytes, executable bits.
- Malformed: EOCD/comment, truncated/oversized directory, 100k/100,001 entries, 16 MiB directory, ZIP64 locator/record/extra truncation, signed/unsigned descriptors, encrypted, multi-disk, method 12, CRC, false sizes, local/central mismatch, overlap, trailing bytes.
- Names: ASCII, spaces, newline, Unicode, `café/日本語/🙂`, UTF-8 flag set/clear, Windows-1252, backslash, absolute, `..`, NUL, empty segment, duplicate home path.
- Size: near `2**32 - 64 MiB`, large record, high-ratio bomb, 16 GiB total, artifact limit.
- Encryption: no ciphertext/keys in archive; encrypted entry rejected; re-encryption through store.
- Workspace later: real GNU pax, gzip -1, base-256 sizes, long names, links, devices, trailing data, cut gzip, cancellation.
- Performance: 100k entries, 1 GiB and near-4 GiB, native overhead, peak RSS, throughput.

## Blockers

1. Native I/O boundary: Wasm cannot meet `FileHandle`/4 GiB.
2. Async streaming and cancellation cannot use the normal record/diff path.
3. Error identity must be reconstructed exactly.
4. Raw ZIP bytes are not reproducible because of fflate and timestamps; decide semantic vs byte equality.
5. ZIP64 write policy: current writer must not emit ZIP64.
6. TextDecoder/windows-1252/UTF-16 name semantics differ.
7. Zod/JSON manifest and record contracts stay TS.
8. Prisma/encryption/storage stay TS.
9. Home archive uses `realpath`, `O_NOFOLLOW`, symlinks and Windows differences.
10. Node gunzip multi-member/trailing semantics need a corpus.
11. Export entry count and total inflated bytes are not capped like import.
12. Postgres/Boat tests need external services and GNU tools.
13. Per-chunk native callbacks may regress the export stream.

## Go/no-go

No-go for production replacement now. Conditional go only after the native bridge preserves error identity, both directions pass, equality is explicitly decided, and the full caller benchmark is neutral or faster.
