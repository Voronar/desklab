#!/usr/bin/env bash
# The upstream sources we build: pinned revisions (patches/sources) plus patches/<name>/*.patch.
#   scripts/sources.sh fetch [name...]   clone what is missing in upstream/ and patch it;
#                                        an existing clone is never touched
#   scripts/sources.sh check [name...]   does upstream/<name> equal pin + patches? Exit 1 if not.
#                                        After changing upstream code, update its patch until this passes.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cmd=${1:?fetch or check}; shift
want=" $* "
tmp=
trap '[ -z "$tmp" ] || rm -rf "$tmp"' EXIT

apply() { # <tree> <name>
  local p
  for p in "$root/patches/$2"/*.patch; do
    patch -d "$1" -p1 -s -N --no-backup-if-mismatch < "$p" || { echo "$2: ${p##*/} does not apply" >&2; return 1; }
  done
}

fetch() { # <name> <url> <rev>
  local dir=$root/upstream/$1
  if [ -e "$dir" ]; then echo "$1: already in upstream/, left alone"; return; fi
  mkdir -p "$root/upstream"
  local new=$root/upstream/.$1.new
  # `set -e` is off in here (the caller tests the result), hence the chain.
  rm -rf "$new" && git init -q "$new" &&
    git -C "$new" remote add origin "$2" &&
    git -C "$new" fetch -q --depth 1 origin "$3" &&
    git -C "$new" -c advice.detachedHead=false checkout -q FETCH_HEAD &&
    apply "$new" "$1" &&
    mv "$new" "$dir" || { echo "$1: fetch failed" >&2; return 1; }
  echo "$1: fetched ${3:0:10} and patched"
}

check() { # <name> <url> <rev>
  local dir=$root/upstream/$1 bad=0 head f
  [ -e "$dir" ] || { echo "$1: missing, run scripts/sources.sh fetch" >&2; return 1; }
  head=$(git -C "$dir" rev-parse HEAD)
  [ "$head" = "$3" ] || { echo "$1: at $head, pinned $3" >&2; return 1; }
  # Only what differs from the pin, or what a patch touches, can be wrong.
  tmp=$(mktemp -d); mkdir "$tmp/tree"
  local files; files=$({ git -C "$dir" diff --name-only HEAD --ignore-submodules
    git -C "$dir" ls-files -o --exclude-standard
    sed -nE 's#^(\+\+\+|---) [ab]/([^\t]*).*#\2#p' "$root/patches/$1"/*.patch; } | sort -u)
  while read -r f; do
    git -C "$dir" cat-file -e "HEAD:$f" 2>/dev/null || continue
    mkdir -p "$tmp/tree/$(dirname "$f")"; git -C "$dir" show "HEAD:$f" > "$tmp/tree/$f"
  done <<< "$files"
  apply "$tmp/tree" "$1" || return 1
  while read -r f; do
    [ -e "$dir/$f" ] || [ -e "$tmp/tree/$f" ] || continue
    cmp -s "$dir/$f" "$tmp/tree/$f" || { echo "$1: $f differs from pin + patches" >&2; bad=1; }
  done <<< "$files"
  rm -rf "$tmp"; tmp=
  [ $bad = 0 ] && echo "$1: ok, ${3:0:10} + $(ls "$root/patches/$1"/*.patch | wc -l) patch(es)"
  return $bad
}

case $cmd in fetch|check) ;; *) echo "unknown command: $cmd" >&2; exit 2 ;; esac
rc=0
while read -r name url rev; do
  case $name in ''|'#'*) continue ;; esac
  [ "$want" = "  " ] || [[ $want == *" $name "* ]] || continue
  $cmd "$name" "$url" "$rev" || rc=1
done < "$root/patches/sources"
exit $rc
