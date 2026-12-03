#!/bin/sh
# One contained Qoder CLI capture. Procedure: README.md.
#
#   sh scripts/capture/qoder/run.sh <node> <package-dir> <tls-dir> <scratch-dir> <name>
#
# Inside `unshare -rn` (a user and network namespace holding only loopback):
# starts capture.ts as the proxy on 127.0.0.1:18770 into <scratch-dir>/cap-<name>,
# then, from <scratch-dir>/work-<name> with `env -i` and a fresh <scratch-dir>/home-<name>
# trusting only <tls-dir>/ca.pem: `qodercli login` (the synthetic device login
# and its 30 s token), a 35 s pause so the token lapses, then
# `qodercli -p "say hi"`. <package-dir> is the unpacked npm `package/`; the
# bundle runs by path, never from inside it.
set -eu
node=${1:-}
pkg=${2:-}
tls=${3:-}
w=${4:-}
name=${5:-}
if [ -z "$name" ]; then
  echo "usage: run.sh <node> <package-dir> <tls-dir> <scratch-dir> <name>" >&2
  exit 2
fi
[ -x "$node" ] || { echo "not an executable: $node" >&2; exit 2; }
[ -f "$pkg/bundle/qodercli.js" ] || { echo "no bundle/qodercli.js in $pkg" >&2; exit 2; }
for f in ca.pem srv.pem srv.key; do
  [ -f "$tls/$f" ] || { echo "no $f in $tls" >&2; exit 2; }
done
here=$(cd "$(dirname "$0")" && pwd)
bun=$(command -v bun)
home=$w/home-$name
[ ! -e "$home" ] || { echo "refusing to reuse $home" >&2; exit 1; }
mkdir -p "$home" "$w/work-$name"
case $(cd "$w/work-$name" && pwd)/ in "$(cd "$pkg" && pwd)"/*)
  echo "the work directory must not be inside the package" >&2
  exit 1
  ;;
esac

unshare -rn sh -eu -c '
  node=$1 pkg=$2 tls=$3 w=$4 name=$5 home=$6 here=$7 bun=$8
  ip link set lo up
  test "$(ip -o link | wc -l)" -eq 1
  "$bun" "$here/capture.ts" 18770 "$tls" "$w/cap-$name" >"$w/recorder-$name.log" 2>&1 &
  recorder=$!
  trap "kill $recorder 2>/dev/null || true" EXIT
  i=0
  until [ -e "$w/cap-$name/ready" ]; do
    i=$((i + 1)); [ $i -lt 50 ] || { echo "recorder did not start" >&2; exit 1; }
    sleep 0.1
  done
  client() {
    (cd "$w/work-$name" && env -i HOME="$home" PATH=/usr/bin:/bin \
      HTTPS_PROXY=http://127.0.0.1:18770 NODE_EXTRA_CA_CERTS="$tls/ca.pem" \
      timeout 120 "$node" "$pkg/bundle/qodercli.js" "$@" </dev/null)
  }
  client login >"$w/out-$name-login.txt" 2>&1
  sleep 35
  client -p "say hi" >"$w/out-$name-p.txt" 2>&1
' sh "$node" "$pkg" "$tls" "$w" "$name" "$home" "$here" "$bun"

echo "captured: $(wc -l <"$w/cap-$name/index.txt") requests in $w/cap-$name"
