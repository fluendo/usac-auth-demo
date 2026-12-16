#!/bin/bash
set -e

interactive=false
developer=false
args=()
for arg in "$@"; do
    case "$arg" in
        -i) interactive=true ;;
        -d) developer=true ;;
        *) args+=("$arg") ;;
    esac
done

if [ "$interactive" = true ]; then
    bash
    exit 0
fi

if [ "$developer" = true ]; then
    if [ -d /devel ]; then
        SRC=/devel
        ( cd "$SRC" && cargo build --release ) || exit 1
        PLAYER=("$SRC/target/release/usac-auth-demo")
    else
        echo "Option -d: Missing repo volume at /devel."
        exit 1
    fi
else
    SRC=/root/usac-demo
    PLAYER=(/root/usac-demo/target/release/usac-auth-demo)
fi

MEDIA_DIR=${USAC_MEDIA_DIR:-/usac/media}

# Certs: --prepare-certs owns validation and generation.
( cd "$SRC" && "${PLAYER[@]}" --prepare-certs ) || {
    echo "Certs: --prepare-certs failed."
    exit 1
}

# Fixture: synthesise a signed clip when the media dir holds nothing playable.
playable=false
for f in "$MEDIA_DIR"/*.mp4; do
    if [ -f "$f" ]; then playable=true; break; fi
done
if [ "$playable" = false ]; then
    echo "Media: no playable file in $MEDIA_DIR, generating fixture"
    "$SRC/recorder/recorder.sh" --fixture || {
        echo "Media: fixture generation failed ($SRC/recorder/recorder.sh --fixture)."
        exit 1
    }
fi

cd "$SRC"
set -x
exec "${PLAYER[@]}" "${args[@]}"
