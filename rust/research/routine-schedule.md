# Routine scheduling Rust boundary

## Verdict

NO-GO for `packages/core/src/routines/schedule.ts` as one bridgeable unit.

Conditional GO only for a split, Node-only `schedule-next` module exposing the six next-run functions, bridged with napi-rs. Keep all formatting, locale, preset, predicate, and direct API-surface functions in TypeScript.

## Why not the whole file

`schedule.ts` exports 24 functions, 4 runtime constants, and 5 types. It is re-exported from `@rakazo/core`, used by web and mobile for formatting/presets, and by API/worker for scheduling. A top-level native import would break web/mobile bundles.

Must stay TypeScript:

- `isOneShotRoutineCron`, `isOneShotRoutineCrons`, `hasMixedOneShotSchedule`
- `defaultCronPreset`, `cronIntervalAmounts`, `clampIntervalAmount`
- `cronFromPreset`, `presetFromCron`, `unevenInterval`
- `russian*`, `polish*`
- `describeCronPreset`, `formatSchedule`, `formatCron`, `localizedClock`
- `resolveRoutineNextRunAt` (identity-sensitive: returns the same Date for one-shot; unused)
- `ENGLISH_CRON_LABELS`, `CronLabels`, and all public types

Candidate split module:

- `nextCronDate`
- `nextRoutineRunDate`
- `nextRoutineRunDateAcross`
- `nextCronDateAcross`
- `nextCronDateAcrossStrict`
- `unevenInterval`

Private Rust support:

- `@once` trim predicate
- `DAY_MS`
- `wallTime`, `instantOfWallTime`
- croner-compatible parser/matcher

## Grammar blocker

`nextCronDate` accepts only five fields, then delegates to croner 10.0.1. Croner supports far more than a standard Rust cron crate:

- `L`, `LW`, `15W`, `5L`, `1#2`, `?`
- names and lowercase names
- day 7 as Sunday, `0-7`
- lists/ranges/steps
- `+` AND mode; default DOM/DOW is OR
- `*/31` in day is valid (day 1); `*/32` throws
- fixed minute plus non-dividing hour step is valid
- year >= 3000 yields `RangeError("Cron expression has no future run: ...")`

A generic `cron` crate will diverge. The parser and observable error messages must be ported from croner 10.0.1. This is the largest work item.

## Timezone blocker

- Node 24.15 uses ICU 78.2 and tzdata 2026a.
- Cached `chrono-tz 0.10.4` bundles tzdata 2025b.
- `validTimezoneOrUtc` uses `Intl.DateTimeFormat` acceptance and falls back to UTC; it is case-insensitive and accepts aliases.
- Keep zone normalization in TypeScript and pass a validated zone to Rust.
- Pin or verify tzdata over every zone/alias in the corpus.

## Date semantics

- Cron fields are wall-clock fields in the zone.
- Repeated wall time: first occurrence.
- Skipped wall time: end of the gap.
- Results are strictly after the input.
- Minute/hour intervals use fixed elapsed ms and ignore the timezone.
- Day intervals use local calendar days and `instantOfWallTime`; a skipped midnight returns to midnight after the change.
- `Across` with one valid recurring cron anchors; zero or multiple use the earliest cron match.
- Invalid Date: minute/hour returns Invalid Date; day/even paths throw TypeError.
- Bridge Dates as epoch milliseconds with a typed wrapper; do not rely on `$date` JSON markers.
- Error classes need a `Class: message` convention because `diff` records messages only.

## Required corpus

- Existing `schedule.test.ts` suite, including 2026 DST matrices and fast-check seeds.
- All zones and aliases in `time-zones.test-support.ts`, plus case variants and invalid zones.
- DST edges: −1 ms, at, +1 ms, ±1 h, ±1 d; Lord Howe 30-minute DST; Cairo/Havana/Santiago skipped midnight; Chatham 45-minute base; repeated midnight.
- Cron grammar valid/invalid table with exact croner messages.
- Epoch 0, negative ms, leap years, month ends, year 1/99/100/9999, invalid/max Date, sub-second ms.
- Anchored interval matrix across all presets and uneven values.
- Across-array one-shot/invalid/multiple/duplicate cases.
- Fresh fuzz and caller-level benchmarks (`nextCronDate`, lateness binary search, creation strict across).

## Blockers

1. Unit granularity: analyzer unit is the whole `routines/` folder; a file split is required.
2. Function-valued `CronLabels` cannot cross JSON.
3. Web/mobile packaging: native import cannot sit in `schedule.ts`.
4. Croner grammar/error parity.
5. tzdata/alias/case parity.
6. Date identity and invalid-Date quirks.
7. Error class loss.
8. Per-call bridge cost.
9. No production enablement path/packaging.
10. JS `trim`/Unicode whitespace and negative-ms `Math.floor` semantics.

## Decision

Do not port until a Node-only split exists and croner/tzdata parity is accepted as first-class. Revisit with a full corpus and benchmark, or keep scheduling in TypeScript until the worker itself moves to Rust.
