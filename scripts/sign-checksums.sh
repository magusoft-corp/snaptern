#!/usr/bin/env bash
# Signs a release's checksum list with minisign and checks the result against the public
# key built into the app. Writes FILE.minisig.
#
# Usage: UPDATE_SIGNING_KEY=... UPDATE_SIGNING_PASSWORD=... scripts/sign-checksums.sh FILE [PUBLIC_KEY_FILE]
#   UPDATE_SIGNING_KEY  the content of the secret key file (docs/RELEASE_SIGNING.md)
set -euo pipefail

file=$1
public=${2:-$(dirname "${BASH_SOURCE[0]}")/../crates/app/update-key.pub}
if [[ -z "${UPDATE_SIGNING_KEY:-}" || -z "${UPDATE_SIGNING_PASSWORD:-}" ]]; then
    echo "::error::UPDATE_SIGNING_KEY or UPDATE_SIGNING_PASSWORD is not set, see docs/RELEASE_SIGNING.md" >&2
    exit 1
fi

secret=$(mktemp)
trap 'rm -f "$secret"' EXIT
printf '%s\n' "$UPDATE_SIGNING_KEY" > "$secret"
printf '%s\n' "$UPDATE_SIGNING_PASSWORD" | minisign -S -s "$secret" -x "$file.minisig" -m "$file"
if ! minisign -V -H -p "$public" -x "$file.minisig" -m "$file"; then
    rm -f "$file.minisig"
    echo "::error::The signing key does not belong to $public" >&2
    exit 1
fi
