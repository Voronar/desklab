#!/usr/bin/env bash
# The installer ISOs in bin/, as listed in guests/images.
#   scripts/images.sh fetch [name...]   download what is missing and verify it
#   scripts/images.sh check [name...]   verify what is there
#   scripts/images.sh path <name>       print where an image is kept
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cmd=${1:-}; [ $# -eq 0 ] || shift
case $cmd in fetch|check|path) ;; *) sed -n '2,5p' "$0"; exit 2 ;; esac
want=" $* " rc=0 seen=0
while read -r name file url sha; do
  case $name in ''|'#'*) continue ;; esac
  [ "$want" = "  " ] || [[ $want == *" $name "* ]] || continue
  seen=1 f=$root/bin/$file
  case $cmd in
    path) echo "$f" ;;
    fetch)
      if [ -f "$f" ]; then echo "$name: already in bin/"; continue; fi
      mkdir -p "$root/bin"
      echo "$name: downloading $file" >&2
      curl -fL --retry 3 -C - -o "$f.part" "$url" && echo "$sha  $f.part" | sha256sum -c --quiet && mv "$f.part" "$f" &&
        echo "$name: ok" || { echo "$name: download failed or wrong checksum ($f.part)" >&2; rc=1; } ;;
    check)
      [ -f "$f" ] || { echo "$name: not downloaded"; rc=1; continue; }
      echo "$sha  $f" | sha256sum -c --quiet && echo "$name: ok" || rc=1 ;;
  esac
done < "$root/guests/images"
[ $seen = 1 ] || { echo "no such image:$want" >&2; exit 2; }
exit $rc
