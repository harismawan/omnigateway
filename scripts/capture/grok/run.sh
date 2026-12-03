#!/bin/sh
# One Grok capture leg, contained. Procedure and what each leg records: README.md.
#
#   sh scripts/capture/grok/run.sh <api-key|session> <grok-binary> <scratch-dir>
#
# Inside `unshare -rn` (a user and network namespace holding only loopback):
# starts capture.ts on 127.0.0.1:18801 into <scratch-dir>/cap-<leg>, then runs
# the client from <scratch-dir>/work-<leg> with `env -i` and a fresh
# <scratch-dir>/home-<leg>:
#   api-key: grok -p, then grok -c -p, with a synthetic XAI_API_KEY;
#   session: grok login --oauth against the recorder's OIDC issuer (browser.sh
#            follows the authorize redirect), a pause so the 20 s first token
#            is due a refresh, then grok -p and grok -c -p.
# CAPTURE_TOOL=1 is set, so the first main turn of each leg is answered with a
# list_dir call. CAPTURE_MODELS / CAPTURE_EXPIRES pass through to the recorder.
# CAPTURE_TLS=<dir> (ca.pem, srv.pem, srv.key) serves HTTPS instead, and the
# client trusts only that CA, through SSL_CERT_FILE.
set -eu
leg=${1:-}
grok=${2:-}
w=${3:-}
case $leg in api-key | session) ;; *)
  echo "usage: run.sh <api-key|session> <grok-binary> <scratch-dir>" >&2
  exit 2
  ;;
esac
[ -x "$grok" ] || { echo "not an executable: $grok" >&2; exit 2; }
[ -d "$w" ] || { echo "not a directory: $w" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
bun=$(command -v bun)
port=18801
tls=${CAPTURE_TLS:-}
scheme=http
if [ -n "$tls" ]; then
  for f in ca.pem srv.pem srv.key; do
    [ -f "$tls/$f" ] || { echo "no $f in $tls" >&2; exit 2; }
  done
  # browser.sh trusts no scratch CA: the TLS repeat is the API-key leg's.
  [ "$leg" = api-key ] || { echo "CAPTURE_TLS is for the api-key leg" >&2; exit 2; }
  scheme=https
fi
home=$w/home-$leg
[ ! -e "$home" ] || { echo "refusing to reuse $home" >&2; exit 1; }
mkdir -p "$home/.grok" "$w/work-$leg"
if [ "$leg" = session ]; then
  # The session leg's issuer: discovery, authorize and token all hit the recorder.
  printf '[grok_com_config.oauth2]\nissuer = "http://127.0.0.1:%s"\n' "$port" >"$home/.grok/config.toml"
fi

unshare -rn sh -eu -c '
  leg=$1 grok=$2 w=$3 home=$4 here=$5 bun=$6 port=$7 scheme=$8 tls=$9
  ip link set lo up
  test "$(ip -o link | wc -l)" -eq 1
  CAPTURE_TOOL=1 "$bun" "$here/capture.ts" "$port" "$w/cap-$leg" >"$w/recorder-$leg.log" 2>&1 &
  recorder=$!
  trap "kill $recorder 2>/dev/null || true" EXIT
  i=0
  # capture.ts writes ready from its listen callback: the port accepts connections.
  until [ -e "$w/cap-$leg/ready" ]; do
    i=$((i + 1)); [ $i -lt 50 ] || { echo "recorder did not start" >&2; exit 1; }
    sleep 0.1
  done
  base=$scheme://127.0.0.1:$port/v1
  client() {
    (cd "$w/work-$leg" && env -i HOME="$home" PATH=/usr/bin:/bin LANG=C.UTF-8 USER=capture \
      ${tls:+"SSL_CERT_FILE=$tls/ca.pem"} \
      GROK_XAI_API_BASE_URL="$base" GROK_CLI_CHAT_PROXY_BASE_URL="$base" \
      "$@" </dev/null)
  }
  if [ "$leg" = api-key ]; then
    key=xai-capture$(printf "%069d" 0)
    client XAI_API_KEY="$key" timeout 90 "$grok" -p "say hi" >"$w/out-$leg-1.txt" 2>&1
    client XAI_API_KEY="$key" timeout 90 "$grok" -c -p "say bye" >"$w/out-$leg-2.txt" 2>&1
  else
    client BROWSER="$here/browser.sh" timeout 90 "$grok" login --oauth >"$w/out-$leg-login.txt" 2>&1
    sleep 2
    client timeout 90 "$grok" -p "say hi" >"$w/out-$leg-1.txt" 2>&1
    client timeout 90 "$grok" -c -p "say bye" >"$w/out-$leg-2.txt" 2>&1
  fi
' sh "$leg" "$grok" "$w" "$home" "$here" "$bun" "$port" "$scheme" "$tls"

echo "captured: $(wc -l <"$w/cap-$leg/index.txt") requests in $w/cap-$leg"
# The client keeps lock slots in /tmp/grok-file-lock-<uid-in-namespace> whatever TMPDIR says.
ls -d /tmp/grok-file-lock-* 2>/dev/null && echo "remove those lock directories after the run (README)" || true
