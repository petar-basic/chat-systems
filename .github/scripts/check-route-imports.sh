#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."

src=backend/api/src

if [ ! -d "$src" ]; then
  echo "check-route-imports: $src is missing" >&2
  exit 2
fi

if ! found=$(find "$src" -name '*.rs' -print0 | sort -z | xargs -0 awk '
  function owner_of(text, at, grouped,    before, depth, i, c) {
    before = substr(text, 1, at - 1)
    sub(/[ \t]+$/, "", before)
    if (before ~ /::$/) {
      before = substr(before, 1, length(before) - 2)
    } else if (grouped && before ~ /[{,]$/) {
      depth = 0
      for (i = length(before); i > 0; i--) {
        c = substr(before, i, 1)
        if (c == "}") {
          depth++
        } else if (c == "{") {
          if (depth == 0) break
          depth--
        }
      }
      if (i == 0) return ""
      before = substr(before, 1, i - 1)
      if (before !~ /::$/) return ""
      before = substr(before, 1, length(before) - 2)
    } else {
      return ""
    }
    if (match(before, /[A-Za-z_][A-Za-z0-9_]*$/)) return substr(before, RSTART)
    return ""
  }

  function scan(text, line, grouped,    rest, offset, token, at, after, owner) {
    rest = text
    offset = 0
    while (match(rest, /[A-Za-z_][A-Za-z0-9_]*/)) {
      token = substr(rest, RSTART, RLENGTH)
      at = offset + RSTART
      offset += RSTART + RLENGTH - 1
      rest = substr(rest, RSTART + RLENGTH)
      if (token != "routes" && token !~ /^[a-z0-9_]+_routes$/) continue
      after = rest
      sub(/^[ \t]+/, "", after)
      if (after ~ /^[(!]/) continue
      owner = owner_of(text, at, grouped)
      if (owner != "") print FILENAME ":" line ":" owner
    }
  }

  FNR == 1 { collecting = 0 }
  {
    sub(/\r$/, "")
    if (collecting) {
      statement = statement " " $0
      if ($0 ~ /;/) {
        scan(statement, started, 1)
        collecting = 0
      }
      next
    }
    if ($0 ~ /^[ \t]*\/\//) next
    if ($0 ~ /^[ \t]*(pub(\([a-z]+\))?[ \t]+)?use[ \t]/) {
      if ($0 ~ /;/) {
        scan($0, FNR, 1)
      } else {
        statement = $0
        started = FNR
        collecting = 1
      }
      next
    }
    scan($0, FNR, 0)
  }
'); then
  echo "check-route-imports: could not read $src" >&2
  exit 2
fi

if [ -z "$found" ]; then
  echo "check-route-imports: found no route paths in $src, not even the router wiring" >&2
  exit 2
fi

hits=
while IFS=: read -r file line owner; do
  inside=${file#"$src"/}
  feature=${inside%%/*}
  case "$inside" in
    openapi.rs | lib.rs | http_tests/*) continue ;;
  esac
  if [ "$owner" != "$feature" ] && [ -d "$src/$owner" ]; then
    hits+="$file:$line:$owner"$'\n'
  fi
done <<< "$found"

if [ -z "$hits" ]; then
  echo "No feature reaches into another feature's route file."
  exit 0
fi

echo "What another feature calls does not belong in a route file (docs/CONTRIBUTING.md, Backend):" >&2
while IFS=: read -r file line owner; do
  echo "::error file=$file,line=$line::Move what this uses out of the $owner route file"
  echo "  $file:$line uses $owner" >&2
done <<< "${hits%$'\n'}"
exit 1
