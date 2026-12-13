#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
exec ./sign-macos-local.sh --pause "$@"
