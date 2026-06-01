#!/usr/bin/env bash
# Install the power-focus desktop file so KWin grants access to
# org_kde_plasma_window_management (required for window tracking).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX=""
DESTDIR=""
BUILD_TYPE=""

usage() {
    cat <<EOF
Usage: $0 [--prefix PREFIX] [--destdir DESTDIR] [--debug|--release]

  --prefix PREFIX    Prefix under which the binary will be installed.
                     Defaults to the repo's target/ directory (dev mode).
  --destdir DESTDIR  Staging root prepended to all install paths (PKGBUILD).
  --debug            Use target/debug binary (dev mode default).
  --release          Use target/release binary (system mode default).
EOF
    exit 1
}

while [[ $# -gt 0 ]]; do
    case $1 in
        --prefix)   PREFIX="$2";          shift 2 ;;
        --destdir)  DESTDIR="$2";         shift 2 ;;
        --debug)    BUILD_TYPE="debug";   shift ;;
        --release)  BUILD_TYPE="release"; shift ;;
        -h|--help)  usage ;;
        *)          echo "Unknown option: $1"; usage ;;
    esac
done

if [[ -z "$BUILD_TYPE" ]]; then
    [[ -n "$PREFIX" ]] && BUILD_TYPE="release" || BUILD_TYPE="debug"
fi

if [[ -n "$PREFIX" ]]; then
    install -Dm755 "$SCRIPT_DIR/target/${BUILD_TYPE}/power-focus" \
        "${DESTDIR}${PREFIX}/bin/power-focus"
    EXEC_PATH="$PREFIX/bin/power-focus"
    DESKTOP_DIR="${DESTDIR}${PREFIX}/share/applications"
else
    EXEC_PATH="$SCRIPT_DIR/target/${BUILD_TYPE}/power-focus"
    DESKTOP_DIR="$HOME/.local/share/applications"
fi

DESKTOP_TEMPLATE="$SCRIPT_DIR/pkg/power-focus.desktop"
DESKTOP_FILE="${DESKTOP_DIR}/power-focus.desktop"

sed "s|@EXEC_PATH@|$EXEC_PATH|g" "$DESKTOP_TEMPLATE" \
    | install -Dm644 /dev/stdin "$DESKTOP_FILE"

if [[ -z "$DESTDIR" ]]; then
    update-desktop-database "$DESKTOP_DIR" 2>/dev/null || true
    kbuildsycoca6 2>/dev/null || true
fi

echo "Installed: $DESKTOP_FILE"
echo "  Exec=$EXEC_PATH"
