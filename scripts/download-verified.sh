#!/usr/bin/env bash
# Sourced by the runtime fetchers and release packaging tools.
download_verified() {
    local url=$1 output=$2 expected=$3 actual
    # Eight retries wait four minutes in total.
    if ! curl --fail --location --silent --show-error --retry 8 "$url" --output "$output"; then
        echo "Could not download $url" >&2
        return 1
    fi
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

# Writes one member of a ZIP archive to output. Runner images can lack unzip
# (Git for Windows on windows-11-arm), so fall back to bsdtar, which reads ZIP
# files and ships with Windows as tar.exe.
unzip_member() {
    local archive=$1 member=$2 output=$3 bsdtar dir status
    if command -v unzip >/dev/null 2>&1; then
        unzip -p "$archive" "$member" > "$output"
        return
    fi
    if [[ -n ${SYSTEMROOT:-} ]]; then
        bsdtar=$(cygpath -u "$SYSTEMROOT")/System32/tar.exe
    else
        bsdtar=bsdtar
    fi
    dir=$(mktemp -d) || return
    # Extract to a file, not stdout, so Windows never writes the member in text mode.
    "$bsdtar" -xf "$archive" -C "$dir" "$member" && mv "$dir/$member" "$output"
    status=$?
    rm -rf "$dir"
    return "$status"
}
