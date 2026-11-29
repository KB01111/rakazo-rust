import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const script = path.join(root, "scripts/checks/dependency-security-preflight.sh");
const hasPosixShell = process.platform !== "win32" && existsSync("/bin/sh");

const fakeDocker = String.raw`#!/bin/sh
case "$FAKE_KIND" in
  present) printf '%s\n' '{"manifests":[]}'; exit 0 ;;
  no-such) printf '%s\n' 'no such manifest: ghcr.io/example/image:tag' >&2; exit 1 ;;
  manifest-unknown) printf '%s\n' 'manifest unknown' >&2; exit 1 ;;
  structured-404) printf '%s\n' 'unexpected status from GET request to https://ghcr.io/v2/example/image/manifests/tag: 404 Not Found' >&2; exit 1 ;;
  auth) printf '%s\n' 'unauthorized: authentication required' >&2; exit 1 ;;
  tls) printf '%s\n' 'tls: failed to verify certificate: x509: certificate not found' >&2; exit 1 ;;
  rate) printf '%s\n' 'toomanyrequests: You have reached your pull rate limit' >&2; exit 1 ;;
  proxy-404) printf '%s\n' '404 page not found' >&2; exit 1 ;;
  unknown) printf '%s\n' 'something unexpected happened' >&2; exit 1 ;;
  *) printf '%s\n' "unknown fake kind: $FAKE_KIND" >&2; exit 2 ;;
esac
`;

test(
  "the published-image preflight skips only genuine missing manifests",
  { skip: hasPosixShell ? false : "requires /bin/sh" },
  () => {
    const temp = mkdtempSync(path.join(tmpdir(), "rakazo-preflight-"));
    const bin = path.join(temp, "bin");
    const emptyBin = path.join(temp, "empty-bin");
    mkdirSync(bin);
    mkdirSync(emptyBin);
    const docker = path.join(bin, "docker");
    writeFileSync(docker, fakeDocker);
    chmodSync(docker, 0o755);

    const output = path.join(temp, "github-output");
    const summary = path.join(temp, "github-summary");
    const run = (kind, withDocker = true) => {
      writeFileSync(output, "");
      writeFileSync(summary, "");
      const result = spawnSync("/bin/sh", [script], {
        encoding: "utf8",
        env: {
          PATH: withDocker ? bin : emptyBin,
          IMAGE_REF: "ghcr.io/example/image:tag",
          GITHUB_OUTPUT: output,
          GITHUB_STEP_SUMMARY: summary,
          FAKE_KIND: kind,
        },
      });
      return {
        result,
        output: readFileSync(output, "utf8"),
        summary: readFileSync(summary, "utf8"),
      };
    };

    const cases = [
      { kind: "present", status: 0, present: "true" },
      { kind: "no-such", status: 0, present: "false", missing: true },
      { kind: "manifest-unknown", status: 0, present: "false", missing: true },
      { kind: "structured-404", status: 0, present: "false", missing: true },
      { kind: "auth", status: 1, error: "unauthorized: authentication required" },
      { kind: "tls", status: 1, error: "certificate not found" },
      { kind: "rate", status: 1, error: "toomanyrequests" },
      { kind: "proxy-404", status: 1, error: "404 page not found" },
      { kind: "unknown", status: 1, error: "something unexpected happened" },
      { kind: "no-docker", status: 1, withDocker: false },
    ];

    try {
      for (const expected of cases) {
        const { result, output: out, summary: report } = run(
          expected.kind,
          expected.withDocker ?? true,
        );
        assert.equal(result.status, expected.status, `${expected.kind}: ${result.stderr}`);
        if (expected.present) {
          assert.equal(out, `present=${expected.present}\n`, expected.kind);
        } else {
          assert.equal(out, "", expected.kind);
        }
        if (expected.missing) {
          assert.match(result.stdout, /::warning::/, expected.kind);
          assert.match(report, /### Skipped/, expected.kind);
          assert.equal(result.stderr, "", expected.kind);
        } else if (expected.status === 0) {
          assert.equal(report, "", expected.kind);
        } else {
          assert.match(result.stderr, /::error::/, expected.kind);
          if (expected.error) {
            assert.match(result.stderr, new RegExp(expected.error), expected.kind);
          }
          assert.equal(report, "", expected.kind);
        }
      }
    } finally {
      rmSync(temp, { recursive: true, force: true });
    }
  },
);
