#!/bin/sh
set -eu

REPO="Mechazawa/phpup"
INSTALL_DIR="${PHPUP_INSTALL_DIR:-$HOME/.local/bin}"

need_cmd() {
    if ! command -v "$1" >/dev/null 2>&1; then
        printf 'error: required command "%s" not found\n' "$1" >&2
        exit 1
    fi
}

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Darwin)
            case "$arch" in
                arm64|aarch64) printf 'aarch64-apple-darwin' ;;
                x86_64) printf 'x86_64-apple-darwin' ;;
                *)
                    printf 'error: unsupported macOS architecture: %s\n' "$arch" >&2
                    exit 1
                    ;;
            esac
            ;;
        Linux)
            case "$arch" in
                x86_64|amd64) printf 'x86_64-unknown-linux-gnu' ;;
                aarch64|arm64) printf 'aarch64-unknown-linux-gnu' ;;
                *)
                    printf 'error: no prebuilt Linux binary for %s; install with `cargo install --git https://github.com/%s`\n' "$arch" "$REPO" >&2
                    exit 1
                    ;;
            esac
            ;;
        *)
            printf 'error: unsupported OS: %s (phpup supports macOS and Linux)\n' "$os" >&2
            exit 1
            ;;
    esac
}

verify_sha256() {
    file="$1"
    expected="$2"
    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$file" | awk '{print $1}')"
    elif command -v shasum >/dev/null 2>&1; then
        actual="$(shasum -a 256 "$file" | awk '{print $1}')"
    else
        printf 'warning: neither sha256sum nor shasum found; skipping checksum verification\n' >&2
        return 0
    fi

    if [ "$actual" != "$expected" ]; then
        printf 'error: SHA-256 mismatch for %s\n  expected: %s\n  actual:   %s\n' "$file" "$expected" "$actual" >&2
        exit 1
    fi
    printf 'SHA-256 verified.\n'
}

main() {
    need_cmd curl
    need_cmd tar
    need_cmd awk

    target="$(detect_target)"

    if [ -n "${PHPUP_VERSION:-}" ]; then
        tag="$PHPUP_VERSION"
    else
        tag="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" \
            | awk -F'"' '/"tag_name":/ { print $4; exit }')"
        if [ -z "$tag" ]; then
            printf 'error: could not determine latest release tag for %s (set PHPUP_VERSION explicitly)\n' "$REPO" >&2
            exit 1
        fi
    fi

    archive="phpup-${tag}-${target}.tar.gz"
    base_url="https://github.com/${REPO}/releases/download/${tag}"

    tmpdir="$(mktemp -d)"
    trap 'rm -rf "$tmpdir"' EXIT INT TERM HUP

    printf 'Downloading %s (%s)...\n' "$archive" "$tag"
    curl -fsSL "${base_url}/${archive}" -o "${tmpdir}/${archive}"
    curl -fsSL "${base_url}/SHA256SUMS.txt" -o "${tmpdir}/SHA256SUMS.txt"

    expected="$(awk -v name="$archive" '$2 == name || $2 == ("*" name) { print $1; exit }' "${tmpdir}/SHA256SUMS.txt")"
    if [ -z "$expected" ]; then
        printf 'error: checksum entry for %s not found in SHA256SUMS.txt\n' "$archive" >&2
        exit 1
    fi

    verify_sha256 "${tmpdir}/${archive}" "$expected"

    if [ "${PHPUP_VERIFY_ATTESTATION:-0}" = "1" ]; then
        need_cmd gh
        gh attestation verify "${tmpdir}/${archive}" --repo "$REPO"
        printf 'Build provenance attestation verified.\n'
    elif command -v gh >/dev/null 2>&1; then
        if gh attestation verify "${tmpdir}/${archive}" --repo "$REPO" >/dev/null 2>&1; then
            printf 'Build provenance attestation verified.\n'
        fi
    fi

    tar -C "$tmpdir" -xzf "${tmpdir}/${archive}"
    mkdir -p "$INSTALL_DIR"
    tmp_bin="${INSTALL_DIR}/.phpup.tmp.$$"
    cp "${tmpdir}/phpup" "$tmp_bin"
    chmod 0755 "$tmp_bin"
    mv -f "$tmp_bin" "${INSTALL_DIR}/phpup"

    printf 'Installed phpup %s to %s/phpup\n\n' "$tag" "$INSTALL_DIR"
    case ":${PATH}:" in
        *":${INSTALL_DIR}:"*) ;;
        *)
            printf 'Add %s to your PATH, e.g.:\n  export PATH="%s:$PATH"\n\n' "$INSTALL_DIR" "$INSTALL_DIR"
            ;;
    esac
    printf 'Next steps:\n'
    printf '  1. Check build dependencies:  phpup doctor\n'
    printf '  2. Add shell setup (zsh):     eval "$(phpup init zsh --auto --prompt)"\n'
    printf '  3. Install PHP:               phpup install 8.4\n'
}

main "$@"
