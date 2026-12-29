#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."

status=0
found=$(grep -rnE 'sqlx::(query|raw_sql|QueryBuilder)' --include='*.rs' backend/api/src) || status=$?

if [ "$status" -gt 1 ]; then
  echo "check-route-sql: could not search backend/api/src" >&2
  exit "$status"
fi

hits=$(grep -E '^[^:]*routes[^:]*:' <<< "$found" || true)

if [ -z "$hits" ]; then
  echo "No SQL in route files."
  exit 0
fi

echo "SQL belongs in a repo, not in a route file (docs/CONTRIBUTING.md, Backend):" >&2
while IFS=: read -r file line _; do
  echo "::error file=$file,line=$line::Move this query to the feature's repo.rs"
  echo "  $file:$line" >&2
done <<< "$hits"
exit 1
