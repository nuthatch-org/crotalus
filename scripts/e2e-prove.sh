#!/usr/bin/env bash
# End-to-end smoke test: scaffold a fresh crate with crotalus, then doctor, check and prove it
# against a real, bootstrapped Rattle checkout.
#
#   RATTLE_HOME=/path/to/rattle scripts/e2e-prove.sh
#
# RATTLE_HOME defaults to ~/rattle-spike/rattle and must contain build/rattle (run ./bootstrap.sh
# there first). Set CROTALUS_BIN to test a prebuilt crotalus instead of building this checkout.
set -euo pipefail

banner() {
    printf '\n==> %s\n' "$*"
}

RATTLE_HOME="${RATTLE_HOME:-$HOME/rattle-spike/rattle}"
export RATTLE_HOME

if [[ ! -x "$RATTLE_HOME/build/rattle" ]]; then
    cat >&2 <<EOF
e2e-prove: no Rattle compiler at $RATTLE_HOME/build/rattle.
Run ./bootstrap.sh in your Rattle checkout and wait for it to finish, or point RATTLE_HOME
at a checkout that has build/rattle. Skipping the smoke test.
EOF
    exit 0
fi

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ -n "${CROTALUS_BIN:-}" ]]; then
    crotalus="$CROTALUS_BIN"
else
    banner "Building crotalus"
    (cd "$repo" && nice -n 10 cargo build --quiet)
    crotalus="$repo/target/debug/crotalus"
fi
[[ -x "$crotalus" ]] || { echo "e2e-prove: $crotalus is not an executable" >&2; exit 1; }

work="$(mktemp -d "${TMPDIR:-/tmp}/crotalus-e2e.XXXXXX")"
trap 'rm -rf "$work"' EXIT
project="$work/smoke"
mkdir -p "$project"

banner "crotalus init --bin --name smoke (in $project)"
"$crotalus" -C "$project" init --bin --name smoke --rattle-path "$RATTLE_HOME"

banner "crotalus doctor"
"$crotalus" -C "$project" doctor

banner "crotalus check"
"$crotalus" -C "$project" check

banner "crotalus prove"
"$crotalus" -C "$project" prove

banner "PASS: init, doctor, check and prove all succeeded against $RATTLE_HOME"
