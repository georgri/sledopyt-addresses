#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
# systemd reads .env with EnvironmentFile. Retain direct invocation for operators.
if [[ -z ${INVOCATION_ID:-} ]]; then
    set -a
    source .env
    set +a
    unset TELEGRAM_BOT_TOKEN
fi
mkdir -p data/.tmp-update
exec 9>data/.data-update.lock
flock -n 9 || { echo "An update is already running"; exit 0; }
bin=/usr/local/lib/sledopyt-addresses
regions=${GAR_OVERLAY_REGIONS:-77,78}
local_kladr=$(realpath -m -- "${KLADR_SOURCE_PATH:-data/BASE.7z}")
local_gar=$(realpath -m -- "${GAR_DATA_PATH:-data/gar_overlay.json}")
[[ "$local_kladr" == "$root/data/"* && "$local_gar" == "$root/data/"* && "$local_kladr" != "$local_gar" ]] || {
    echo "Expected two distinct database paths inside $root/data" >&2
    exit 1
}
manifest="$root/data/.sledopyt-release"
stage=$(mktemp -d "$root/data/.tmp-update/run.XXXXXX")
socket="$stage/relay.sock"
publishing=0
restore_file() {
    if [[ -f "$1" ]]; then
        [[ "$1" -ef "$2" ]] || mv -f "$1" "$2"
    else
        rm -f -- "$2"
    fi
}
cleanup() {
    local rc=$?
    trap - EXIT
    set +e
    if ((publishing)); then
        restore_file "$stage/old-kladr" "$local_kladr"
        restore_file "$stage/old-gar" "$local_gar"
        systemctl restart sledopyt-addresses.service
    fi
    if [[ -S "$socket" ]]; then ssh -S "$socket" -O exit "$DOWNLOAD_RELAY_HOST" >/dev/null 2>&1; fi
    rm -rf -- "$stage"
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
gar_proxy=()
if [[ -n "${DOWNLOAD_RELAY_HOST:-}" ]]; then
    port=${RELAY_SOCKS_PORT:-1080}
    ssh -i "${DOWNLOAD_RELAY_SSH_KEY:-/root/.ssh/id_rsa_georgri_github}" \
        -o BatchMode=yes -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o ExitOnForwardFailure=yes \
        -M -S "$socket" -fnNT -D "127.0.0.1:$port" "$DOWNLOAD_RELAY_HOST"
    export HTTPS_PROXY="socks5h://127.0.0.1:$port" HTTP_PROXY="socks5h://127.0.0.1:$port"
    export NO_PROXY=localhost,127.0.0.1
    # Go 1.22 uses the socks5 scheme and sends the destination hostname to the relay.
    gar_proxy=(HTTPS_PROXY="socks5://127.0.0.1:$port" HTTP_PROXY="socks5://127.0.0.1:$port")
fi

curl -fsSL --retry 3 --connect-timeout 15 --max-time 120 \
    https://fias.nalog.ru/WebServices/Public/GetAllDownloadFileInfo -o "$stage/releases.json"
python3 - "$stage/releases.json" > "$stage/urls" <<'PY'
import json, sys
from urllib.parse import urlsplit
with open(sys.argv[1]) as f:
    versions = sorted(json.load(f), key=lambda row: int(row["VersionId"]), reverse=True)
# KLADR and GAR have different publication schedules.
for field in ("Kladr47ZUrl", "GarXMLFullURL"):
    link = next((row[field] for row in versions if row.get(field)), "")
    url = urlsplit(link)
    if url.scheme != "https" or url.netloc != "fias-file.nalog.ru" or not url.path.startswith("/downloads/"):
        raise SystemExit(f"Missing official release URL for {field}")
    print(link)
PY
mapfile -t urls < "$stage/urls"
printf '%s\n' "${urls[0]}" "${urls[1]}" "$regions" "house-parts-v1" "$local_kladr" "$local_gar" > "$stage/manifest"
if [[ -s "$local_kladr" && -s "$local_gar" ]] && cmp -s "$manifest" "$stage/manifest"; then
    echo "Both address databases are up to date"
    exit 0
fi
printf 'KLADR %s\nGAR %s\n' "${urls[@]}"
old=()
if [[ -f "$manifest" ]]; then mapfile -t old < "$manifest"; fi
if [[ "${old[0]:-}" == "${urls[0]}" && "${old[4]:-}" == "$local_kladr" && -s "$local_kladr" ]]; then
    ln "$local_kladr" "$stage/BASE.7z"
else
    curl -fLsS --retry 3 --connect-timeout 20 --max-time 1200 "${urls[0]}" -o "$stage/BASE.7z"
fi
if [[ "${old[1]:-}" == "${urls[1]}" && "${old[2]:-}" == "$regions" && "${old[3]:-}" == house-parts-v1 && "${old[5]:-}" == "$local_gar" && -s "$local_gar" ]]; then
    ln "$local_gar" "$stage/gar_overlay.json"
else
    env "${gar_proxy[@]}" GOMEMLIMIT=1GiB GOGC=50 "$bin/gar-fetch" \
        -zip-url "${urls[1]}" -regions "$regions" -out "$stage/gar_overlay.json"
fi
KLADR_SOURCE_PATH="$stage/BASE.7z" GAR_DATA_PATH="$stage/gar_overlay.json" \
    ONESHOT_CITY_CODE=77000000000 ONESHOT_FORMULA=10 ONESHOT_LIMIT=1 \
    "$bin/sledopyt-addresses" > "$stage/check"
grep -q 'matches=1$' "$stage/check"
mkdir -p "$(dirname "$local_kladr")" "$(dirname "$local_gar")"
if [[ -f "$local_kladr" ]]; then ln "$local_kladr" "$stage/old-kladr"; fi
if [[ -f "$local_gar" ]]; then ln "$local_gar" "$stage/old-gar"; fi
publishing=1
if ! [[ "$stage/BASE.7z" -ef "$local_kladr" ]]; then mv -f "$stage/BASE.7z" "$local_kladr"; fi
if ! [[ "$stage/gar_overlay.json" -ef "$local_gar" ]]; then mv -f "$stage/gar_overlay.json" "$local_gar"; fi
systemctl restart sledopyt-addresses.service
unit=sledopyt-addresses.service
invocation=$(systemctl show -p InvocationID --value "$unit")
[[ "$invocation" =~ ^[0-9a-f]{32}$ ]]
for ((i=0;i<90;i++)); do
    if ! systemctl is-active --quiet "$unit" || [[ "$(systemctl show -p InvocationID --value "$unit")" != "$invocation" ]]; then
        echo "Bot stopped or restarted while checking the new databases" >&2
        exit 1
    fi
    if journalctl --quiet --no-pager -o cat -n 1 "_SYSTEMD_INVOCATION_ID=$invocation" \
            --grep='^Telegram long polling ready$' | grep -Fxq 'Telegram long polling ready'; then
        mv -f "$stage/manifest" "$manifest"
        publishing=0
        echo "Updated databases loaded; Telegram polling is ready"
        exit 0
    fi
    sleep 2
done
echo "Bot did not become ready after the update" >&2
exit 1
