# sledopyt-addresses

Telegram bot for city orienteering game "Sledopyt".  
It finds `street + house` variants that satisfy a user formula (for example: `1 + 3*x2 - 4*x5 + "б"`), using official KLADR data (`BASE.7z` from nalog/FIAS updates) and optional GAR overlay for selected regions.

## Features

- Long polling Telegram bot (no webhook needed).
- Fuzzy city search by name (`/cityname <query>`, up to 50 variants).
- City selection from loaded KLADR dataset (`/city <code>`).
- Per-user city persistence in local JSON (`user_id -> city_code`).
- Formula parsing, normalization, validation.
- Search by formula over chosen city + all its descendant KLADR codes.
- Pagination for matches (`/more`, 50 results per page).
- Optional sorting of formula results by distance to current location (location share after prompt, or `/loc` + `/sortdistance`).
- After distance sorting, bot sends a map link with as many nearest geocoded points as safely fit in URL length.
- Optional GAR overlay: municipal/admin regions as selectable "cities" with their streets/houses.
- Native systemd deployment and optional Docker Compose setup.

## Formula syntax

Supported:

- integers (`1`, `-4`)
- variables `x1`, `x2`, ... (`xN` = number in Russian alphabet of N-th letter in street name)
- `+`, `-`
- parentheses, multiplication on either side, and arithmetic division with `:` or `÷`; each address component must evaluate to a positive integer
- optional suffix letter in quotes: `+ "б"`

Example:

```text
1 + 3*x2 - 4*x5 + "б"
```

### Sledopyt addresses and numbered streets

Use `N` for the letter count of the spoken street name. For example, `Донская → N-1` gives 6, and `9 Мая → N` gives 11. Spaces, punctuation and the street type are omitted.

Use independent expressions for each address component. For example, `дом X3+1, корп. X5+3`, `X2/7`, `12/3к2стр1`, or `7 лит. А`. Slash separates two parts of one house number. A plain numerator returns registered fractional addresses too. Use `X2 с дробным номером` to require a denominator, `корпус X1-X4` for an unspecified base, or `X1+2 с наибольшим чётным корпусом` for the largest even corpus. If a number exists only with further corpus/building details, results retain the registry labels. A name supplied before an arrow provides the letters independently of the address street, e.g. `Стройковская → (X2-X3)/(X8-2), стр. X5-3`. A search for a plain `7` does not match the denominator of `6/7`.

The letter sequence uses Russian spoken street names and includes **ё**. It excludes the street type. On **9 Мая**, the second letter of **Девятого Мая** is **Е** (6). In **Пятый Донской**, the third letter is **Т** (20), the fifth is **Й** (11), so the compound formula above gives **21 корп. 14**. Ordinals, month names, years and anniversary names are handled from their spelling. Local names with irregular readings may differ.

Use `/street ул пер` to select multiple types, `/street` for current settings, or `/street все` to clear. The choice is saved per Telegram user. `пр` includes both проезд and проспект. Use `пр-д` or `пр-кт` for a single type. For CLI queries, set `ONESHOT_STREET_TYPES`.

Players can select urban-type settlements such as Кратово through `/cityname Кратово`. `/cityname раменский` also finds the city Раменское. For an unspecified house letter, send `дом X2+1 с литерой`. To request a particular letter use `12А` or `12, литера А`.

Distance sorting runs in the background. `/cancel` stops the current player's geocoding request and keeps their search results.

## KLADR source and parsing

Official source format:

- archive: `BASE.7z`
- tables used:
  - `KLADR.DBF` (settlements metadata/name)
  - `STREET.DBF` (streets)
  - `DOMA.DBF` (houses)

The service accepts `KLADR_SOURCE_PATH` as:

- path to `BASE.7z`, or
- path to already extracted directory containing these DBF files.

## GAR overlay for selected regions (optional)

To add administrative/municipal regions with streets/houses, generate overlay JSON from official `gar_xml.zip` without downloading full archive:

```bash
go run ./cmd/gar-fetch -regions 77,78 -out ./data/gar_overlay.json
```

The utility:

- reads ZIP index over HTTP range requests,
- downloads only required per-region files (`AS_ADDR_OBJ`, `AS_HOUSES`, `AS_ADM_HIERARCHY`, `AS_MUN_HIERARCHY`),
- builds compact JSON with regions -> streets -> houses.

Then set `GAR_DATA_PATH` to this JSON file.

`docker-compose` now runs GAR bootstrap automatically on deployment (default regions: `77,78`) and writes `/app/data/gar_overlay.json`.

## Address index

The Rust bot streams KLADR records from the three DBF files. It stores each distinct house label once and keeps a sorted list of numeric label IDs per street. Street letters and city search keys are prepared during loading. Formula searches visit the selected city's code range and check house IDs by binary search.

The separate Go command `gar-fetch` prepares the GAR overlay for the scheduled updater. On startup, the bot reads the existing overlay, user selections (including legacy single-city records) and geocoding cache.

## Configuration

Environment variables:

- `TELEGRAM_BOT_TOKEN` - required.
- `KLADR_SOURCE_PATH` - required (`/app/data/BASE.7z` in Docker example).
- `GAR_DATA_PATH` - optional path to generated GAR overlay JSON.
- `GAR_OVERLAY_REGIONS` - optional regions for GAR bootstrap/updater (`77,78` default).
- `DOWNLOAD_RELAY_HOST` - optional SSH host for network relay during data updates (for servers without direct access to FIAS endpoints).
- `DOWNLOAD_RELAY_SSH_KEY` - SSH identity for the optional relay. Pin the verified host key first. Forwarding to `fias.nalog.ru:443` and `fias-file.nalog.ru:443` is sufficient.
- `RELAY_SOCKS_PORT` - optional local SOCKS proxy port for relay tunnel (`1080` default).
- `USER_STATE_PATH` - optional (`data/user_state.json` default).
- `GEOCODE_CACHE_PATH` - optional path for persisted OpenStreetMap geocode cache (`data/geocode_cache.json` default).
- `NOMINATIM_USER_AGENT` - optional User-Agent for OpenStreetMap Nominatim requests.
- `NOMINATIM_EMAIL` - optional contact email for Nominatim query parameter.

Example:

```bash
cp .env.example .env
# edit .env
```

## Local run

```bash
# Install Rust 1.90+ and 7-Zip (the 7z executable is used for BASE.7z).
TELEGRAM_BOT_TOKEN=... \
KLADR_SOURCE_PATH=/absolute/path/to/BASE.7z \
GAR_DATA_PATH=./data/gar_overlay.json \
USER_STATE_PATH=./data/user_state.json \
cargo run --release --locked
```

## Docker run

```bash
cp .env.example .env
# set real token and paths in .env
docker compose up --build -d
docker compose logs -f
```

## VPS deployment with systemd

The units use `/root/sledopyt-addresses` as their working directory. Install the release binaries on the server and keep the databases, user state and geocoding cache under `data/`. On Ubuntu 22.04 the `p7zip-full` package supplies the `7z` executable. The updater also uses Bash, curl, OpenSSH, Python 3 and flock.

Build on a compatible Linux system with Rust 1.90+ and Go, or install matching release binaries. Run these commands from the project directory:

```bash
cargo build --release --locked --bin sledopyt-addresses
CGO_ENABLED=0 go build -o /tmp/sledopyt-gar-fetch ./cmd/gar-fetch
sudo install -d /usr/local/lib/sledopyt-addresses
sudo install -m 755 target/release/sledopyt-addresses /usr/local/lib/sledopyt-addresses/
sudo install -m 755 /tmp/sledopyt-gar-fetch /usr/local/lib/sledopyt-addresses/gar-fetch
```

On first installation, copy `.env.example` to `.env` and set the Telegram token. When migrating from Compose, stop its service and change any `/app/data/` paths in the existing `.env` to `data/`, preserving the files and other settings.

```bash
sudo install -m 644 deploy/systemd/sledopyt-* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable sledopyt-addresses.service
sudo systemctl start sledopyt-data-update.service
sudo systemctl enable --now sledopyt-addresses.service sledopyt-data-update.timer
```

The updater checks KLADR and GAR releases independently. It stages the data, runs an offline Moscow search against the staged files, then publishes them and checks Telegram polling for the new systemd invocation. If startup fails it restores the prior databases. The daily timer runs at 05:00 with up to 10 minutes of random delay. Use `journalctl -u sledopyt-data-update.service` to inspect a run.

## Testing for large cities (Moscow / Moscow region)

Run `cargo test --locked` for the offline command flow. To measure index loading and searches on real data, create an output directory, then run `cargo run --release --locked --example measure -- /path/to/output` with `KLADR_SOURCE_PATH` and `GAR_DATA_PATH` set. The example writes ordered TSV results and reports median and p95 search times.

For a single offline query, set `ONESHOT_CITY_CODE`, `ONESHOT_FORMULA` and optionally `ONESHOT_LIMIT` (0 returns all matches). This mode does not contact Telegram.
