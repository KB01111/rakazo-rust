#!/bin/sh
# Runs before Caddy in the opt-in production edge overlay. The base production stack may use a
# custom Caddyfile (Cloudflare, another CDN, or a local extension) through CADDYFILE_PATH, but the
# overlay's own EDGE_CADDYFILE_PATH defaults to Caddyfile.edge. Caddyfile.edge has no trusted
# proxies, CDN client header, origin allowlist, or :80 blocks, so silently running it would drop
# protections the operator already had. Refuse to start until the operator supplies the copied
# custom file with the edge's @rust matcher and handler.
set -eu

if [ -n "${CADDYFILE_PATH:-}" ] && [ -z "${EDGE_CADDYFILE_PATH:-}" ]; then
  printf '%s\n' \
    "Refusing to start: CADDYFILE_PATH is set but EDGE_CADDYFILE_PATH is not." \
    "Copy the custom Caddyfile, add Caddyfile.edge's @rust matcher and handle block, and set" \
    "EDGE_CADDYFILE_PATH to that copy. Otherwise trusted_proxies, CF-Connecting-IP, the" \
    "cloudflare_only allowlist, and the :80 blocks would be lost." >&2
  exit 1
fi

# The pinned image's CMD starts with `caddy`. Accept that legacy shape too, so the guard works
# whether the caller supplies Caddy's own arguments or the image's original command.
if [ "${1:-}" = "caddy" ]; then
  shift
fi

# CADDY_BIN lets the repository check exercise both branches without starting Caddy.
exec "${CADDY_BIN:-/usr/bin/caddy}" "$@"
