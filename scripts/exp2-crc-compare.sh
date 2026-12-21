#!/usr/bin/env bash
# Compare per-frame CRCs: producer log (lines "... seq N ... crc 0x...") vs
# dlp-check log. Exit 0 only if every frame matches.
set -euo pipefail
prod=${1:?producer log} chk=${2:?dlp-check log}
grep -h 'buffer [0-9]* .*modifier' "$chk" | head -3
join <(grep -o 'seq [0-9]* buffer [0-9]* crc 0x[0-9a-f]*' "$prod" | awk '{print $2, $6}' | sort) \
     <(grep -o 'seq [0-9]* buffer [0-9]* crc 0x[0-9a-f]*' "$chk"  | awk '{print $2, $6}' | sort) |
awk '{n++; if ($2 == $3) ok++; else if (bad++ < 5) print "MISMATCH seq", $1, $2, "vs", $3}
     END {printf "frames compared %d, match %d, mismatch %d -> %s\n", n, ok, n-ok, (n>0 && ok==n) ? "PASS" : "FAIL"; exit !(n>0 && ok==n)}'
