#!/bin/sh
set -eu

cd "$(dirname "$0")"
ROOT=$(CDPATH= cd -- ../.. && pwd)
CANOPUS_DIR="$ROOT/canopus"
. "$CANOPUS_DIR/env.sh"

exec canopus package --build "$@"
