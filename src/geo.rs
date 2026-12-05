use crate::{index::Address, storage};
use anyhow::{Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Mutex;
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
struct Coord {
    lat: f64,
    lon: f64,
}
#[derive(Clone, Copy, Deserialize, Serialize)]
struct Entry {
    found: bool,
    coord: Coord,
}
pub struct Geocoder {
    http: Client,
    email: String,
    path: PathBuf,
    cache: Mutex<HashMap<String, Entry>>,
    next: tokio::sync::Mutex<Instant>,
    endpoint: String,
}
impl Geocoder {
    pub fn new(path: PathBuf, agent: String, email: String) -> Result<Self> {
        let http = Client::builder()
            .user_agent(agent)
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self {
            http,
            email,
            cache: Mutex::new(storage::read(&path)?),
            path,
            next: tokio::sync::Mutex::new(Instant::now()),
            endpoint: "https://nominatim.openstreetmap.org/search".into(),
        })
    }
    #[cfg(test)]
    pub(crate) fn set_test_endpoint(&mut self, endpoint: String) {
        self.endpoint = endpoint;
    }
    async fn lookup(&self, query: &str) -> Result<Option<(f64, f64)>> {
        let key = query
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(e) = self.cache.lock().unwrap().get(&key) {
            return Ok(e.found.then_some((e.coord.lat, e.coord.lon)));
        }
        // The provider accepts one request at a time. An aborted task releases this guard,
        // including while it waits on the HTTP response. Cache hits bypass the provider queue.
        let mut next = self.next.lock().await;
        if let Some(e) = self.cache.lock().unwrap().get(&key) {
            return Ok(e.found.then_some((e.coord.lat, e.coord.lon)));
        }
        tokio::time::sleep_until((*next).into()).await;
        *next = Instant::now() + Duration::from_secs(1);
        let mut req = self
            .http
            .get(&self.endpoint)
            .header("Accept", "application/json")
            .query(&[
                ("q", query),
                ("format", "jsonv2"),
                ("limit", "1"),
                ("addressdetails", "0"),
            ]);
        if !self.email.trim().is_empty() {
            req = req.query(&[("email", self.email.trim())]);
        }
        #[derive(Deserialize)]
        struct Hit {
            lat: String,
            lon: String,
        }
        let hits: Vec<Hit> = req
            .send()
            .await
            .map_err(|e| e.without_url())?
            .error_for_status()
            .map_err(|e| e.without_url())?
            .json()
            .await?;
        let pos = hits
            .first()
            .map(|h| -> Result<_> { Ok((h.lat.parse::<f64>()?, h.lon.parse::<f64>()?)) })
            .transpose()?;
        let entry = Entry {
            found: pos.is_some(),
            coord: pos.map(|(lat, lon)| Coord { lat, lon }).unwrap_or_default(),
        };
        let mut cache = self.cache.lock().unwrap();
        cache.insert(key, entry);
        storage::save(&self.path, &*cache).context("saving geocode cache")?;
        Ok(pos)
    }
    pub async fn sort(&self, items: &mut [Address], origin: (f64, f64)) -> Result<()> {
        for item in &mut *items {
            let mut found = None;
            for query in queries(item) {
                if let Some(c) = self.lookup(&query).await? {
                    found = Some(c);
                    break;
                }
            }
            item.location = found;
            item.km = found.map(|c| distance(origin, c));
        }
        items.sort_by(|a, b| {
            match (a.km, b.km) {
                (Some(a), Some(b)) => a.total_cmp(&b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            }
            .then_with(|| (&a.city, &a.street, &a.house).cmp(&(&b.city, &b.street, &b.house)))
        });
        Ok(())
    }
}
fn queries(m: &Address) -> Vec<String> {
    let mut city: Vec<_> = m.city.split_whitespace().collect();
    if city.len() > 1
        && matches!(
            city.last()
                .unwrap()
                .trim_matches([' ', '.'])
                .to_lowercase()
                .as_str(),
            "г" | "город" | "р-н" | "район" | "рн" | "окр" | "округ"
        )
    {
        city.pop();
    }
    let city = city.join(" ");
    let mut parts: Vec<_> = m.street.split_whitespace().collect();
    let last = parts
        .last()
        .copied()
        .unwrap_or("")
        .trim_matches([' ', '.'])
        .to_lowercase();
    let expanded = match last.as_str() {
        "ул" => "улица",
        "пр-кт" | "пркт" => "проспект",
        "пер" => "переулок",
        "б-р" | "бул" => "бульвар",
        "наб" => "набережная",
        "ш" => "шоссе",
        "пл" => "площадь",
        "пр-д" | "проезд" => "проезд",
        "ал" => "аллея",
        "туп" => "тупик",
        "мкр" => "микрорайон",
        _ => "",
    };
    if !expanded.is_empty() {
        parts.pop();
        parts.push(expanded);
    }
    let street = parts.join(" ");
    let first = if parts.len() > 1
        && matches!(
            parts
                .last()
                .unwrap()
                .to_lowercase()
                .trim_matches([' ', '.']),
            "улица"
                | "проспект"
                | "переулок"
                | "бульвар"
                | "набережная"
                | "шоссе"
                | "площадь"
                | "проезд"
                | "аллея"
                | "тупик"
                | "микрорайон"
        ) {
        format!(
            "{} {}",
            parts.last().unwrap(),
            parts[..parts.len() - 1].join(" ")
        )
    } else {
        street.clone()
    };
    let mut pairs = vec![(&*city, &*street), (&*street, &*city), (&*first, &*city)];
    if city != m.city.trim() || street != m.street.trim() {
        pairs.push((m.city.trim(), m.street.trim()));
    }
    let mut out = Vec::new();
    for (a, b) in pairs {
        for s in [
            format!("{a}, {b}, {}, Россия", m.house.trim()),
            format!("{a}, {b}, Россия"),
        ] {
            let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}
fn distance((a, b): (f64, f64), (c, d): (f64, f64)) -> f64 {
    let h = ((c - a).to_radians() / 2.).sin().powi(2)
        + a.to_radians().cos() * c.to_radians().cos() * ((d - b).to_radians() / 2.).sin().powi(2);
    12742. * h.clamp(0., 1.).sqrt().asin()
}
pub fn map_link(items: &[Address]) -> Option<(usize, String)> {
    for compact in [false, true] {
        let mut features = Vec::new();
        let mut best = None;
        for item in items {
            let Some((lat, lon)) = item.location else {
                continue;
            };
            let properties = if compact {
                json!({"i":features.len()+1})
            } else {
                json!({"n":format!("{}, {}, {}",item.city,item.street,sledopyt_addresses::house::display(&item.house))})
            };
            let round = |n: f64| (n * 1e5).round() / 1e5;
            features.push(json!({"type":"Feature","geometry":{"type":"Point","coordinates":[round(lon),round(lat)]},"properties":properties}));
            let payload = format!(
                "data:application/json,{}",
                json!({"type":"FeatureCollection","features":features})
            );
            let encoded: String =
                url::form_urlencoded::byte_serialize(payload.as_bytes()).collect();
            let url = format!("https://geojson.io/#data={encoded}");
            if url.len() > 3500 {
                break;
            }
            best = Some((features.len(), url));
        }
        if best.is_some() {
            return best;
        }
    }
    None
}
