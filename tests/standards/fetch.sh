#!/bin/sh
# Downloads the web-platform-tests that Thistle is checked against:
# tests/standards/fetch.sh <empty directory>
set -eu
commit=52f566c6b35484e59055aabe7ec7314bc90188a1
directories=$(cat "$(dirname "$0")/directories.txt")
mkdir -p "$1"
cd "$1"
git init -q
git remote add origin https://github.com/web-platform-tests/wpt.git
# shellcheck disable=SC2086
git sparse-checkout set $directories
git fetch -q --depth 1 --filter=blob:none origin "$commit"
git checkout -q FETCH_HEAD
