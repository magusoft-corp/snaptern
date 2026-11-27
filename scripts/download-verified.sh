#!/usr/bin/env bash
# Sourced by the runtime fetchers and release packaging tools.
download_verified() {
    local url=$1 output=$2 expected=$3 actual
    curl --fail --location --silent --show-error --retry 3 "$url" --output "$output" || return
    if command -v sha256sum >/dev/null 2>&1; then
        actual=$(sha256sum "$output") || return
    else
        actual=$(shasum -a 256 "$output") || return
    fi
    if [[ ${actual%% *} != "$expected" ]]; then
        printf 'SHA-256 mismatch for %s\nExpected %s, got %s\n' "$url" "$expected" "${actual%% *}" >&2
        return 1
    fi
}
