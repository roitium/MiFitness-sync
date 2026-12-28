#!/bin/sh
if [ -z "${CANOPUS_DIR:-}" ]; then
    if [ -n "${BASH_VERSION:-}" ]; then
        _canopus_self=${BASH_SOURCE[0]}
    else
        _canopus_self=$0
    fi
    CANOPUS_DIR=$(CDPATH= cd -- "$(dirname -- "$_canopus_self")" && pwd)
    unset _canopus_self
fi

_canopus_repo=$(CDPATH= cd -- "$CANOPUS_DIR/.." && pwd)

export CANOPUS_ROOT="$CANOPUS_DIR"
export CANOPUS_HOME="${CANOPUS_HOME:-$CANOPUS_DIR/home}"
export PATH="$CANOPUS_DIR/bin:$PATH"
export CC="${CC:-/usr/bin/clang}"
export LD="$_canopus_repo/toolchains/llvm/bin/ld.lld"
export AR="$_canopus_repo/toolchains/llvm/bin/llvm-ar"
unset _canopus_repo
