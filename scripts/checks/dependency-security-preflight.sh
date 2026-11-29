#!/bin/sh
# Classifies the scheduled image-tag preflight. Only a genuine missing tag is a skip; every other
# registry, auth, TLS, rate-limit, network, or tool failure must fail the security job.
set -u

image="${IMAGE_REF:?IMAGE_REF is required}"
error=$(docker manifest inspect "$image" 2>&1 >/dev/null)
status=$?

if [ "$status" -eq 0 ]; then
  printf 'present=true\n' >> "${GITHUB_OUTPUT:?GITHUB_OUTPUT is required}"
  exit 0
fi

case "$error" in
  "no such manifest:"*) missing=1 ;;
  *"manifest unknown"*) missing=1 ;;
  *"unexpected status from GET request to"*"/manifests/"*": 404 Not Found"*) missing=1 ;;
  *) missing=0 ;;
esac

if [ "$missing" -eq 1 ]; then
  printf 'present=false\n' >> "${GITHUB_OUTPUT:?GITHUB_OUTPUT is required}"
  printf '::warning::Skipping %s: the tag is not published yet.\n' "$image"
  {
    printf '### Skipped %s\n' "$image"
    printf '\n'
    printf 'The tag is not published yet. The scheduled scan will cover it after the next publish.\n'
  } >> "${GITHUB_STEP_SUMMARY:?GITHUB_STEP_SUMMARY is required}"
  exit 0
fi

if [ -n "$error" ]; then
  printf '%s\n' "$error" >&2
fi
printf '::error::Could not inspect %s: refusing to skip the security scan.\n' "$image" >&2
exit 1
