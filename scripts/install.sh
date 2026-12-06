#!/bin/sh
# VaultRelay zero-compile installer for macOS and Linux.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/waterdolphinkiller/vaultrelay/main/scripts/install.sh | sh
#
# Optional environment variables:
#   VAULTRELAY_VERSION      Release tag to install (e.g. v0.1.0). Defaults to latest.
#   VAULTRELAY_INSTALL_DIR  Destination bin directory. Defaults to "$HOME/.local/bin".

set -eu

REPO="waterdolphinkiller/vaultrelay"
BIN_NAME="vaultrelay"
INSTALL_DIR="${VAULTRELAY_INSTALL_DIR:-${HOME}/.local/bin}"

say() {
    printf '%s\n' "$*"
}

err() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

need_cmd() {
    if ! command -v "$1" >/dev/null 2>&1; then
        err "required command '$1' was not found in PATH"
    fi
}

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Darwin)
            os_part="apple-darwin"
            ;;
        Linux)
            os_part="unknown-linux-gnu"
            ;;
        *)
            err "unsupported operating system '${os}'. On Windows, use scripts/install.ps1."
            ;;
    esac

    case "$arch" in
        x86_64|amd64)
            arch_part="x86_64"
            ;;
        arm64|aarch64)
            arch_part="aarch64"
            ;;
        *)
            err "unsupported CPU architecture '${arch}' for ${os}"
            ;;
    esac

    printf '%s-%s' "$arch_part" "$os_part"
}

download_file() {
    url="$1"
    dest="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 3 --output "$dest" "$url"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO "$dest" "$url"
    else
        err "either 'curl' or 'wget' is required to download VaultRelay"
    fi
}

compute_sha256() {
    file="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$file" | awk '{ print $1 }'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$file" | awk '{ print $1 }'
    else
        err "neither 'sha256sum' nor 'shasum' is available to verify checksums"
    fi
}

main() {
    need_cmd uname
    need_cmd tar
    need_cmd awk
    need_cmd mktemp

    target="$(detect_target)"
    asset="vaultrelay-${target}.tar.gz"

    if [ -n "${VAULTRELAY_VERSION:-}" ] && [ "${VAULTRELAY_VERSION}" != "latest" ]; then
        case "${VAULTRELAY_VERSION}" in
            v*) tag="${VAULTRELAY_VERSION}" ;;
            *)  tag="v${VAULTRELAY_VERSION}" ;;
        esac
        base_url="https://github.com/${REPO}/releases/download/${tag}"
        version_label="${tag}"
    else
        base_url="https://github.com/${REPO}/releases/latest/download"
        version_label="latest"
    fi

    tmp_dir="$(mktemp -d)"
    trap 'rm -rf "$tmp_dir"' EXIT INT TERM

    archive_path="${tmp_dir}/${asset}"
    checksums_path="${tmp_dir}/SHA256SUMS.txt"

    say "Installing VaultRelay (${version_label}) for ${target}..."
    download_file "${base_url}/${asset}" "$archive_path"
    download_file "${base_url}/SHA256SUMS.txt" "$checksums_path"

    expected_hash="$(awk -v f="$asset" '$2 == f || $2 == ("*" f) { print tolower($1); exit }' "$checksums_path")"
    if [ -z "$expected_hash" ]; then
        err "checksum entry for '${asset}' not found in SHA256SUMS.txt"
    fi

    actual_hash="$(compute_sha256 "$archive_path" | tr '[:upper:]' '[:lower:]')"
    if [ "$actual_hash" != "$expected_hash" ]; then
        err "SHA-256 verification failed for ${asset} (expected ${expected_hash}, got ${actual_hash})"
    fi
    say "Verified SHA-256 checksum (${actual_hash})."

    extract_dir="${tmp_dir}/extract"
    mkdir -p "$extract_dir"
    tar -xzf "$archive_path" -C "$extract_dir"

    if [ ! -f "${extract_dir}/${BIN_NAME}" ]; then
        err "expected binary '${BIN_NAME}' was not found inside ${asset}"
    fi

    mkdir -p "$INSTALL_DIR"
    if command -v install >/dev/null 2>&1; then
        install -m 755 "${extract_dir}/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}"
    else
        cp "${extract_dir}/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}"
        chmod 755 "${INSTALL_DIR}/${BIN_NAME}"
    fi

    say ""
    if "${INSTALL_DIR}/${BIN_NAME}" --version >/dev/null 2>&1; then
        installed_ver="$("${INSTALL_DIR}/${BIN_NAME}" --version)"
        say "Installed ${installed_ver} to ${INSTALL_DIR}/${BIN_NAME}"
    else
        say "Installed ${BIN_NAME} to ${INSTALL_DIR}/${BIN_NAME}"
    fi

    case ":${PATH}:" in
        *":${INSTALL_DIR}:"*)
            ;;
        *)
            say ""
            say "NOTE: '${INSTALL_DIR}' is not currently in your PATH."
            say "Add it to your shell profile (~/.zshrc or ~/.bashrc):"
            say "  export PATH=\"${INSTALL_DIR}:\$PATH\""
            ;;
    esac

    say ""
    say "Next step:"
    say "  vaultrelay init ~/MyObsidianVault --scope Projects,Decisions,Pitfalls"
}

main "$@"
