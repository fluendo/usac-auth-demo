#!/bin/bash
set -e

BIN=/root/mhas-demo/target/release/usac-auth-demo

# Argument hijacking
for arg in "$@"; do [ "$arg" = "-i" ] && interactive=true; done
for arg in "$@"; do [ "$arg" = "-d" ] && developer=true; done

# Easy interactive mode for debugging
if [ "$interactive" = true ]; then
    bash
    exit 0
fi

# Faster iterative recompilation if repo is volume'd at /devel
if [ "$developer" = true ]; then
    if [ -d /devel ]; then
        cd /devel
        set -x
        exec cargo run -- "$@"
        exit 0
    else
        echo "Option -d: Missing repo volume at /devel."
        exit 1
    fi
fi

# Normal startup
set -x
exec "$BIN" "$@"
