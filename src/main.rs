use anyhow::{Context, Result};
use sledopyt_addresses::{formula, index};
use std::{
    env,
    path::{Path, PathBuf},
    time::Instant,
};
mod bot;
mod geo;
mod storage;

fn setting(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.into())
}
fn main() -> Result<()> {
    let source = env::var("KLADR_SOURCE_PATH").context("KLADR_SOURCE_PATH is required")?;
    let gar = setting("GAR_DATA_PATH", &setting("GAR77_DATA_PATH", ""));
    let start = Instant::now();
    let idx = index::Index::load(
        Path::new(&source),
        (!gar.is_empty()).then(|| Path::new(&gar)),
    )?;
    eprintln!(
        "loaded {} cities in {:.3}s",
        idx.cities.len(),
        start.elapsed().as_secs_f64()
    );
    let city = setting("ONESHOT_CITY_CODE", "");
    let expr = setting("ONESHOT_FORMULA", "");
    if !city.is_empty() && !expr.is_empty() {
        let f = formula::Formula::parse(&expr)?;
        let limit = setting("ONESHOT_LIMIT", "30").parse().unwrap_or(30);
        let kinds = sledopyt_addresses::street::parse(&setting("ONESHOT_STREET_TYPES", ""));
        let rows = idx.find_filtered(&city, &f, limit, &kinds);
        println!(
            "one-shot city={city} formula={} matches={}",
            f.normalized,
            rows.len()
        );
        for m in rows {
            println!("{}, {}", m.street, sledopyt_addresses::house::address_label(&m.house));
        }
        return Ok(());
    }
    let token = env::var("TELEGRAM_BOT_TOKEN").context("TELEGRAM_BOT_TOKEN is required")?;
    anyhow::ensure!(!token.is_empty(), "TELEGRAM_BOT_TOKEN is required");
    let geo = geo::Geocoder::new(
        PathBuf::from(setting("GEOCODE_CACHE_PATH", "data/geocode_cache.json")),
        setting(
            "NOMINATIM_USER_AGENT",
            "sledopyt-addresses/1.0 (https://github.com/georgri/sledopyt-addresses)",
        ),
        setting("NOMINATIM_EMAIL", ""),
    )?;
    bot::Bot::new(
        &token,
        idx,
        geo,
        setting("USER_STATE_PATH", "data/user_state.json").into(),
    )?
    .run();
    Ok(())
}
