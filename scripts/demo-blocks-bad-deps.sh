#!/usr/bin/env bash
# Shows crotalus refusing bad dependencies. Needs no bazel, no Rattle compiler, no network.
# Usage: scripts/demo-blocks-bad-deps.sh            (builds with cargo if CROTALUS is unset)
set -u
here="$(cd "$(dirname "$0")/.." && pwd)"
if [ -z "${CROTALUS:-}" ]; then
  (cd "$here" && cargo build --quiet) || exit 1
  CROTALUS="$here/target/debug/crotalus"
fi
ws="$(mktemp -d)"
trap 'rm -rf "$ws"' EXIT
cd "$ws"
run() { echo "$ crotalus $*"; "$CROTALUS" "$@" 2>&1 | sed "s|$ws|WS|g"; echo "(exit ${PIPESTATUS[0]})"; echo; }
quiet() { "$CROTALUS" "$@" >/dev/null 2>&1; }

for n in leaf lib; do quiet -C "$n" init --lib --name "$n"; done
quiet -C app init --bin --name app

echo "== 1. a proved crate cannot depend on an unproved one =="
sed -i 's/^proved = true/proved = false/' leaf/Rattle.toml
run -C app add leaf --path ../leaf

echo "== 2. an axiom hides in a dependency =="
printf 'axiom trust_me : Bool\n' > lib/specs/lib.antt
quiet -C app add lib --path ../lib
run -C app check

echo "== 3. a vacuous requires proves anything =="
printf 'fn f(x: u8)\n  requires { false }\n{ }\n' > lib/src/lib.rt
printf '' > lib/specs/lib.antt
quiet -C app sync
run -C app check

echo "== 4. the trust report =="
run -C app report

echo "== 5. a dependency changed after it was locked =="
printf '' > lib/src/lib.rt
quiet -C app sync
echo '// edited after the lock' >> lib/src/lib.rt
run -C app check
