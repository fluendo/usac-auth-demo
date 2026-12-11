#!/bin/bash
set -e

interactive=false
developer=true  # FIXME set to false or inherit from env/compose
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
        cd /devel
        set -x
        exec cargo run --release -- "${args[@]}"
    else
        echo "Option -d: Missing repo volume at /devel."
        exit 1
    fi
fi

BIN=/root/usac-demo/target/release/usac-auth-demo
set -x
exec "$BIN" "${args[@]}"
