// Reads one JSON request per line. The expected address never enters find_filtered.
use anyhow::Result;
use serde::Deserialize;
use serde_json::json;
use sledopyt_addresses::{
    formula::{Formula, street_name},
    index::Index,
    street::canonical,
};
use std::{
    io::{self, BufRead, Write},
    path::Path,
};

#[derive(Deserialize)]
struct Query {
    city: String,
    formula: String,
    street: String,
    target_city: Option<String>,
}

fn street_key(s: &str) -> (String, String) {
    let (name, kind) = s.rsplit_once(' ').unwrap_or((s, ""));
    let name = name
        .to_lowercase()
        .replace('ё', "е")
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    (name, canonical(&kind.to_lowercase()).into_owned())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let kladr = args.next().expect("pass the KLADR archive or directory");
    let overlay = args.next();
    let index = Index::load(Path::new(&kladr), overlay.as_deref().map(Path::new))?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let q: Query = serde_json::from_str(&line?)?;
        let target = q.target_city.as_ref().unwrap_or(&q.city);
        let Some(city) = index.cities.get(target).map(|c| &c.name) else {
            writeln!(out, r#"{{"error":"unknown target city"}}"#)?;
            continue;
        };
        if !index.cities.contains_key(&q.city) {
            writeln!(out, r#"{{"error":"unknown search area"}}"#)?;
            continue;
        }
        let result = match Formula::parse(&q.formula) {
            Err(e) => json!({"error":e.to_string()}),
            Ok(f) => {
                let hits = index.find_filtered(&q.city, &f, 0, &[]);
                let key = street_key(&q.street);
                let mut on_street = std::collections::BTreeSet::new();
                for hit in &hits {
                    if &hit.city == city && street_key(&hit.street) == key {
                        on_street.insert(&hit.house);
                    }
                }
                let (name, kind) = q.street.rsplit_once(' ').unwrap_or((&q.street, ""));
                json!({"computed": f.house_for(&street_name(name,kind)), "houses": on_street, "total":hits.len()})
            }
        };
        serde_json::to_writer(&mut out, &result)?;
        writeln!(out)?;
    }
    Ok(())
}
