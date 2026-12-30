#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."

src=backend/api/src
baseline=.github/scripts/repo-access-baseline.txt

if [ ! -f "$src/state.rs" ]; then
  echo "check-repo-access: $src/state.rs is missing" >&2
  exit 2
fi

found=$(find "$src" -name '*.rs' ! -path "$src/http_tests/*" ! -name 'tests.rs' ! -name 'state.rs' ! -name 'lib.rs' -print0 |
  sort -z |
  SRC="$src" xargs -0 perl -0777 -ne '
    BEGIN {
      open my $state, "<", "$ENV{SRC}/state.rs" or die "state.rs: $!";
      local $/;
      my $text = <$state>;
      my %module;
      $module{$2} = $1 while $text =~ /use\s+crate::(\w+)(?:::\w+)*::(\w+Repo)\b/g;
      while ($text =~ /pub\s+(\w+_repo):\s*(?:crate::(\w+)::[\w:]*|(\w+)),/g) {
        $owner{$1} = $2 // $module{$3} // die "no owner known for $1\n";
      }
      die "no repositories found in state.rs\n" unless %owner;
    }
    (my $inside = $ARGV) =~ s{^\Q$ENV{SRC}\E/}{};
    (my $feature = $inside) =~ s{(/.*|\.rs)$}{};
    while (/\bstate\s*\.\s*(\w+_repo)\b/g) {
      print "$feature $1\n" if exists $owner{$1} && $owner{$1} ne $feature;
    }
  ' | LC_ALL=C sort -u)

if [ -z "$found" ]; then
  echo "check-repo-access: found no repository use at all in $src" >&2
  exit 2
fi

if [ "${1:-}" = "--update" ]; then
  printf '%s\n' "$found" > "$baseline"
  echo "Wrote $baseline."
  exit 0
fi

added=$(LC_ALL=C comm -13 "$baseline" <(printf '%s\n' "$found"))
gone=$(LC_ALL=C comm -23 "$baseline" <(printf '%s\n' "$found"))

if [ -n "$added" ]; then
  echo "A feature asks another feature's service, not its repo (docs/CONTRIBUTING.md, Backend):" >&2
  while read -r feature repo; do
    echo "::error::$feature now uses $repo directly; call the service of the feature that owns it"
  done <<< "$added"
fi
if [ -n "$gone" ]; then
  echo "These pairs are no longer used; run $0 --update to drop them from the baseline:" >&2
  while read -r pair; do echo "::error file=$baseline::$pair is gone"; done <<< "$gone"
fi
[ -z "$added$gone" ] || exit 1
echo "No new cross-feature repository access."
