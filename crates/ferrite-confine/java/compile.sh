#!/bin/sh
# Compiles ferrite/SandboxedFiles.java into sandboxed-files.jar, which is part of the
# program on Windows, so that building Ferrite needs no JDK. With --check, it
# only says whether the jar is what the source compiles to.
#
# Needs a JDK 17 or newer. The classes work from Java 8 on.
set -eu
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir "$work/new"
javac --release 8 -Xlint:-options -g:none -d "$work/new" ferrite/SandboxedFiles.java
printf '%s\n' "Can-Retransform-Classes: true" "Premain-Class: ferrite.SandboxedFiles" >"$work/manifest"

if [ "${1:-}" = --check ]; then
    mkdir "$work/old"
    unzip -q sandboxed-files.jar -d "$work/old"
    grep -v '^\(Manifest-Version\|Created-By\): \|^.\{0,1\}$' "$work/old/META-INF/MANIFEST.MF" |
        tr -d '\r' | sort | diff - "$work/manifest"
    diff -r "$work/old/ferrite" "$work/new/ferrite"
    echo "sandboxed-files.jar is what the source compiles to"
else
    jar --create --file sandboxed-files.jar --date 2026-12-30T00:00:00Z \
        --manifest "$work/manifest" -C "$work/new" ferrite
fi
