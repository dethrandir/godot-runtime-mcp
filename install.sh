#!/bin/sh
set -eu

REPO="dethrandir/godot-runtime-mcp"
BIN_NAME="godot-runtime-mcp"
DEFAULT_INSTALL_DIR="${GODOT_RUNTIME_MCP_INSTALL_DIR:-$HOME/.local/bin}"

NO_INIT="${GODOT_MCP_NO_INIT:-0}"
NO_SETUP="${GODOT_MCP_NO_SETUP:-0}"
NO_SKILL="${GODOT_MCP_NO_SKILL:-0}"
FROM_SOURCE="${GODOT_MCP_FROM_SOURCE:-0}"
AGENTS="${GODOT_MCP_AGENTS:-}"
DRY_RUN="${GODOT_MCP_DRY_RUN:-0}"
INSTALL_DIR="$DEFAULT_INSTALL_DIR"

usage() {
    cat <<EOF
godot-runtime-mcp installer

Usage:
  curl -fsSL https://raw.githubusercontent.com/$REPO/main/install.sh | sh
  wget -qO- https://raw.githubusercontent.com/$REPO/main/install.sh | sh
  curl -fsSL https://raw.githubusercontent.com/$REPO/main/install.sh | sh -s -- [OPTIONS]

Options:
  --no-init         Skip running \`godot-runtime-mcp init --non-interactive --skip-setup\`
  --no-setup        Skip running \`godot-runtime-mcp setup\`
  --no-skill        Skip installing the companion skill via \`npx skills add\`
  --from-source     Skip GitHub Releases download and build with \`cargo install\`
  --agents <csv>    Configure only specific agent IDs (passed to \`setup --agents <csv>\`)
  --dry-run         Preview actions without modifying binaries or agent configs
  -h, --help        Show this help message and exit

Environment overrides:
  GODOT_RUNTIME_MCP_INSTALL_DIR  Target directory for prebuilt binary (default: ~/.local/bin)
  GODOT_MCP_NO_INIT=1            Same as --no-init
  GODOT_MCP_NO_SETUP=1           Same as --no-setup
  GODOT_MCP_NO_SKILL=1           Same as --no-skill
  GODOT_MCP_FROM_SOURCE=1        Same as --from-source
  GODOT_MCP_AGENTS=<csv>         Same as --agents <csv>
  GODOT_MCP_DRY_RUN=1            Same as --dry-run
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --no-init)
            NO_INIT=1
            shift
            ;;
        --no-setup)
            NO_SETUP=1
            shift
            ;;
        --no-skill)
            NO_SKILL=1
            shift
            ;;
        --from-source)
            FROM_SOURCE=1
            shift
            ;;
        --agents)
            if [ "$#" -lt 2 ]; then
                echo "Error: --agents requires a comma-separated value" >&2
                exit 1
            fi
            AGENTS="$2"
            shift 2
            ;;
        --agents=*)
            AGENTS="${1#--agents=}"
            shift
            ;;
        --dry-run)
            DRY_RUN=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Error: unknown option '$1'" >&2
            usage >&2
            exit 1
            ;;
    esac
done

detect_target() {
    os="$(uname -s 2>/dev/null || printf unknown)"
    arch="$(uname -m 2>/dev/null || printf unknown)"
    case "$os:$arch" in
        Linux:x86_64|Linux:amd64)
            printf "x86_64-unknown-linux-gnu"
            ;;
        Linux:aarch64|Linux:arm64)
            printf "aarch64-unknown-linux-gnu"
            ;;
        Darwin:x86_64)
            # Intel macOS has no prebuilt release and falls back to source.
            printf ""
            ;;
        Darwin:arm64|Darwin:aarch64)
            printf "aarch64-apple-darwin"
            ;;
        *)
            printf ""
            ;;
    esac
}

find_cargo() {
    if command -v cargo >/dev/null 2>&1; then
        command -v cargo
        return 0
    fi
    if [ -x "$HOME/.cargo/bin/cargo" ]; then
        printf "%s" "$HOME/.cargo/bin/cargo"
        return 0
    fi
    return 1
}

download_file() {
    url="$1"
    dest="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -o "$dest" "$url"
        return $?
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$dest" "$url"
        return $?
    else
        return 127
    fi
}

find_existing_bin() {
    if [ -x "$INSTALL_DIR/$BIN_NAME" ]; then
        printf "%s" "$INSTALL_DIR/$BIN_NAME"
        return 0
    fi
    if command -v "$BIN_NAME" >/dev/null 2>&1; then
        command -v "$BIN_NAME"
        return 0
    fi
    if [ -x "${CARGO_HOME:-$HOME/.cargo}/bin/$BIN_NAME" ]; then
        printf "%s" "${CARGO_HOME:-$HOME/.cargo}/bin/$BIN_NAME"
        return 0
    fi
    return 1
}

BIN=""
TARGET="$(detect_target)"

echo "==> Step 1/4: Install $BIN_NAME"
if [ "$DRY_RUN" = "1" ]; then
    if [ "$FROM_SOURCE" != "1" ] && [ -n "$TARGET" ]; then
        echo "[dry-run] Would try prebuilt release: https://github.com/$REPO/releases/latest/download/$BIN_NAME-$TARGET.tar.gz -> $INSTALL_DIR/$BIN_NAME"
        echo "[dry-run] Would fall back to \`cargo install --git https://github.com/$REPO --locked\` if no release asset exists"
    else
        echo "[dry-run] Would build from source via \`cargo install --git https://github.com/$REPO --locked\`"
    fi
    BIN="$(find_existing_bin || true)"
else
    INSTALLED_PREBUILT=0
    if [ "$FROM_SOURCE" != "1" ] && [ -n "$TARGET" ]; then
        TARBALL_URL="https://github.com/$REPO/releases/latest/download/$BIN_NAME-$TARGET.tar.gz"
        TMP_DIR="$(mktemp -d 2>/dev/null || mktemp -d -t godot-mcp)"
        trap 'rm -rf "$TMP_DIR"' EXIT
        TARBALL_PATH="$TMP_DIR/$BIN_NAME.tar.gz"
        echo "Checking prebuilt release for $TARGET..."
        if download_file "$TARBALL_URL" "$TARBALL_PATH" 2>/dev/null; then
            EXTRACT_DIR="$TMP_DIR/extract"
            mkdir -p "$EXTRACT_DIR"
            if tar -xzf "$TARBALL_PATH" -C "$EXTRACT_DIR"; then
                EXTRACTED_BIN=""
                if [ -f "$EXTRACT_DIR/$BIN_NAME" ]; then
                    EXTRACTED_BIN="$EXTRACT_DIR/$BIN_NAME"
                else
                    EXTRACTED_BIN="$(find "$EXTRACT_DIR" -type f -name "$BIN_NAME" | head -n 1 || true)"
                fi
                if [ -n "$EXTRACTED_BIN" ] && [ -f "$EXTRACTED_BIN" ]; then
                    mkdir -p "$INSTALL_DIR"
                    cp "$EXTRACTED_BIN" "$INSTALL_DIR/$BIN_NAME"
                    chmod +x "$INSTALL_DIR/$BIN_NAME"
                    BIN="$INSTALL_DIR/$BIN_NAME"
                    INSTALLED_PREBUILT=1
                    echo "Installed prebuilt binary to $BIN"
                fi
            fi
        fi
        rm -rf "$TMP_DIR"
        trap - EXIT
    fi

    if [ "$INSTALLED_PREBUILT" != "1" ]; then
        if [ "$FROM_SOURCE" != "1" ]; then
            echo "No prebuilt release asset installed; falling back to building from source with cargo..."
        fi
        if ! CARGO_BIN="$(find_cargo)"; then
            echo "Error: Rust toolchain (cargo) not found." >&2
            echo "Install Rust via rustup first:" >&2
            echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
            echo "Then re-run this installer." >&2
            exit 1
        fi
        "$CARGO_BIN" install --git "https://github.com/$REPO" --locked
        CARGO_BIN_DIR="${CARGO_HOME:-$HOME/.cargo}/bin"
        if [ -x "$CARGO_BIN_DIR/$BIN_NAME" ]; then
            BIN="$CARGO_BIN_DIR/$BIN_NAME"
        elif command -v "$BIN_NAME" >/dev/null 2>&1; then
            BIN="$(command -v "$BIN_NAME")"
        else
            echo "Error: cargo install succeeded, but $BIN_NAME was not found in $CARGO_BIN_DIR or PATH." >&2
            exit 1
        fi
        echo "Installed binary from source to $BIN"
    fi
fi

echo "==> Step 2/4: Initialize Godot & display probe (init)"
if [ "$NO_INIT" = "1" ]; then
    echo "Skipped (--no-init)."
elif [ "$DRY_RUN" = "1" ]; then
    echo "[dry-run] Would run: ${BIN:-$BIN_NAME} init --non-interactive --skip-setup"
else
    if ! "$BIN" init --non-interactive --skip-setup; then
        echo "Warning: \`$BIN_NAME init\` did not complete (Godot 4 may not be installed or on PATH yet). Continuing setup; run \`$BIN_NAME init\` later once Godot 4 is installed." >&2
    fi
fi

echo "==> Step 3/4: Configure coding agents (setup)"
if [ "$NO_SETUP" = "1" ]; then
    echo "Skipped (--no-setup)."
else
    if [ -n "$AGENTS" ]; then
        SETUP_DESC="setup --agents $AGENTS"
    else
        SETUP_DESC="setup --all"
    fi

    if [ "$DRY_RUN" = "1" ]; then
        echo "[dry-run] Would run: ${BIN:-$BIN_NAME} $SETUP_DESC --dry-run"
    else
        if [ -n "$AGENTS" ]; then
            "$BIN" setup --agents "$AGENTS"
        else
            "$BIN" setup --all
        fi
    fi
fi

echo "==> Step 4/4: Install companion agent skill"
if [ "$NO_SKILL" = "1" ]; then
    echo "Skipped (--no-skill)."
elif [ "$DRY_RUN" = "1" ]; then
    if command -v npx >/dev/null 2>&1; then
        echo "[dry-run] Would run: npx -y skills add $REPO -g -y"
    else
        echo "[dry-run] Optional: install Node.js/npx to run \`npx skills add $REPO\`"
    fi
else
    if command -v npx >/dev/null 2>&1; then
        if ! npx -y skills add "$REPO" -g -y; then
            echo "Warning: \`npx skills add $REPO\` failed (offline or npm unavailable). You can retry later." >&2
        fi
    else
        echo "Optional: install the companion skill later with \`npx skills add $REPO\` (requires Node.js/npx)."
    fi
fi

echo ""
echo "Summary:"
if [ -n "$BIN" ]; then
    echo "  Binary: $BIN"
    BIN_DIR="$(dirname "$BIN")"
    case ":${PATH:-}:" in
        *":$BIN_DIR:"*) ;;
        *)
            echo "  PATH note: add $BIN_DIR to your PATH (e.g. export PATH=\"$BIN_DIR:\$PATH\")"
            ;;
    esac
else
    echo "  Binary target: $INSTALL_DIR/$BIN_NAME"
fi
echo "  Check environment: $BIN_NAME doctor"
echo "  Re-run agent setup anytime: $BIN_NAME setup --all"
