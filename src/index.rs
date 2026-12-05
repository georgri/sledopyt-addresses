use crate::{
    dbf::{Tables, decode},
    formula::{Formula, letters},
};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::BufReader,
    path::Path,
};

#[derive(Default)]
pub struct City {
    pub name: String,
    pub kind: String,
    streets: Vec<Street>,
}
struct Street {
    display: Box<str>,
    letters: Box<[u8]>,
    houses: Vec<u32>,
    kind: u16,
}
impl Street {
    fn new(name: &str, kind: &str, types: &mut HashMap<String, u16>) -> Self {
        let canonical = crate::street::canonical(&kind.to_lowercase()).into_owned();
        let next = types.len() as u16;
        let kind_id = *types.entry(canonical).or_insert(next);
        Self {
            display: format!("{name} {kind}").trim().into(),
            letters: letters(name, kind),
            kind: kind_id,
            houses: Vec::new(),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Address {
    pub city: String,
    pub street: String,
    pub house: String,
    pub location: Option<(f64, f64)>,
    pub km: Option<f64>,
}
#[derive(Default)]
pub struct Index {
    pub cities: BTreeMap<String, City>,
    dictionary: HashMap<Box<str>, u32>,
    suggestions: Vec<(String, String)>,
    types: HashMap<String, u16>,
}

fn intern(dict: &mut HashMap<Box<str>, u32>, s: &str) -> u32 {
    if let Some(id) = dict.get(s) {
        return *id;
    }
    let id = u32::try_from(dict.len()).expect("house dictionary exceeds 4 billion entries");
    dict.insert(s.into(), id);
    id
}
fn add_houses(raw: &str, corpus: &str, dict: &mut HashMap<Box<str>, u32>, ids: &mut Vec<u32>) {
    let raw = crate::house::database_labels(raw);
    let mut add = |part: &str| {
        if corpus.is_empty() {
            ids.push(intern(dict, part));
        } else {
            for k in corpus
                .split([',', ';'])
                .map(str::trim)
                .filter(|k| !k.is_empty())
            {
                ids.push(intern(dict, &format!("{part}к{k}")));
            }
        }
    };
    for part in raw
        .split(|c: char| c.is_ascii_whitespace() || matches!(c, ',' | ';'))
        .filter(|s| !s.is_empty())
    {
        let part = part.trim_matches('.');
        if let Some((a, b)) = part.split_once('-') {
            if a.bytes().all(|n| n.is_ascii_digit()) && b.bytes().all(|n| n.is_ascii_digit()) {
                if let (Ok(lo), Ok(hi)) = (a.parse::<u64>(), b.parse::<u64>()) {
                    if lo > 0 && hi >= lo && hi - lo <= 200 {
                        for i in lo..=hi {
                            add(&i.to_string());
                        }
                        continue;
                    }
                }
            }
        }
        add(part);
    }
}
pub fn prefix(code: &str) -> &str {
    let p = code.trim_end_matches('0');
    if p.is_empty() { code } else { p }
}
pub fn searchable(kind: &str) -> bool {
    let s = kind.trim().to_lowercase().replace(['.', ' ', '-', '_'], "");
    matches!(
        s.as_str(),
        "г" | "город"
            | "рн"
            | "район"
            | "окр"
            | "округ"
            | "ао"
            | "мкр"
            | "микрорайон"
            | "тер"
            | "территория"
            | "внтерг"
            | "внутригородскаятерритория"
    )
}
fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
#[derive(Deserialize)]
struct Overlay {
    #[serde(default)]
    regions: Vec<Region>,
}
#[derive(Deserialize)]
struct Region {
    code: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    socr: String,
    #[serde(default)]
    streets: Vec<GarStreet>,
}
#[derive(Deserialize)]
struct GarStreet {
    name: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    houses: Vec<String>,
}

impl Index {
    pub fn load(source: &Path, overlay: Option<&Path>) -> Result<Self> {
        let tables = Tables::open(source)?;
        let mut cities = Vec::<City>::new();
        let mut city_ids = HashMap::<String, usize>::new();
        tables.rows(
            "KLADR.DBF",
            ["CODE", "NAME", "SOCR"],
            |[code, name, kind]| {
                if code.len() < 11 || !code.ends_with(b"00") || name.is_empty() {
                    return Ok(());
                }
                let code = std::str::from_utf8(&code[..11])?;
                let k = decode(kind);
                let name = format!("{} {}", decode(name).trim(), k.trim())
                    .trim()
                    .to_owned();
                let id = *city_ids.entry(code.into()).or_insert_with(|| {
                    cities.push(City::default());
                    cities.len() - 1
                });
                cities[id].name = name;
                cities[id].kind = k.trim().into();
                Ok(())
            },
        )?;
        let mut types = HashMap::new();
        let mut street_ids = HashMap::<[u8; 17], (usize, usize)>::new();
        tables.rows(
            "STREET.DBF",
            ["CODE", "NAME", "SOCR"],
            |[code, name, kind]| {
                if code.len() < 17 || !code.ends_with(b"00") || name.is_empty() {
                    return Ok(());
                }
                let citycode = std::str::from_utf8(&code[..11])?;
                let id = match city_ids.get(citycode) {
                    Some(i) => *i,
                    None => {
                        let id = cities.len();
                        cities.push(City {
                            name: citycode.into(),
                            ..Default::default()
                        });
                        city_ids.insert(citycode.into(), id);
                        id
                    }
                };
                let streets = &mut cities[id].streets;
                street_ids.insert(code[..17].try_into()?, (id, streets.len()));
                streets.push(Street::new(
                    decode(name).trim(),
                    decode(kind).trim(),
                    &mut types,
                ));
                Ok(())
            },
        )?;
        let mut dictionary = HashMap::new();
        tables.rows(
            "DOMA.DBF",
            ["CODE", "NAME", "?KORP"],
            |[code, name, korp]| {
                if code.len() >= 17 && !name.is_empty() {
                    let key: &[u8; 17] = code[..17].try_into()?;
                    if let Some(&(c, s)) = street_ids.get(key) {
                        let text = decode(name);
                        let corpus = decode(korp).trim().to_lowercase();
                        if text.is_ascii() {
                            add_houses(
                                &text,
                                &corpus,
                                &mut dictionary,
                                &mut cities[c].streets[s].houses,
                            );
                        } else {
                            add_houses(
                                &text.to_lowercase(),
                                &corpus,
                                &mut dictionary,
                                &mut cities[c].streets[s].houses,
                            );
                        }
                    }
                }
                Ok(())
            },
        )?;
        drop(street_ids);
        let mut idx = Index {
            dictionary,
            types,
            ..Default::default()
        };
        for (code, id) in city_ids {
            idx.cities.insert(code, std::mem::take(&mut cities[id]));
        }
        drop(cities);
        if let Some(path) = overlay {
            match File::open(path) {
                Ok(f) => idx
                    .merge(serde_json::from_reader(BufReader::new(f)).context("GAR overlay JSON")?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!("GAR overlay is not available yet, continuing with KLADR")
                }
                Err(e) => return Err(e.into()),
            }
        }
        let mut counts = HashMap::<Box<str>, usize>::new();
        for (code, city) in &mut idx.cities {
            for street in &mut city.streets {
                street.houses.sort_unstable();
                street.houses.dedup();
                street.houses.shrink_to_fit();
            }
            if !city.streets.is_empty() {
                for (i, c) in code.char_indices() {
                    let p = &code[..i + c.len_utf8()];
                    if let Some(n) = counts.get_mut(p) {
                        *n += city.streets.len();
                    } else {
                        counts.insert(p.into(), city.streets.len());
                    }
                }
            }
        }
        let mut suggestions: Vec<_> = idx
            .cities
            .iter()
            .filter(|(_, city)| searchable(&city.kind))
            .collect();
        suggestions.sort_by(|(a, ca), (b, cb)| {
            counts
                .get(prefix(b))
                .cmp(&counts.get(prefix(a)))
                .then_with(|| ca.name.cmp(&cb.name))
                .then_with(|| a.cmp(b))
        });
        idx.suggestions = suggestions
            .into_iter()
            .map(|(code, city)| (code.clone(), normalize(&city.name)))
            .collect();
        Ok(idx)
    }
    fn merge(&mut self, overlay: Overlay) {
        for region in overlay.regions {
            let code = region.code.trim();
            if code.is_empty() {
                continue;
            }
            let name = region.name.trim();
            let mut city = City {
                name: if name.is_empty() {
                    code.into()
                } else {
                    name.into()
                },
                kind: region.socr.trim().into(),
                ..Default::default()
            };
            for st in region.streets {
                if st.name.trim().is_empty() {
                    continue;
                }
                let mut street = Street::new(st.name.trim(), st.kind.trim(), &mut self.types);
                for h in st.houses {
                    let h = h.trim().to_lowercase();
                    if !h.is_empty() {
                        street.houses.push(intern(&mut self.dictionary, &h));
                    }
                }
                if !street.houses.is_empty() {
                    city.streets.push(street);
                }
            }
            if !city.streets.is_empty() {
                self.cities.insert(code.into(), city);
            }
        }
    }
    pub fn city_path(&self, code: &str) -> String {
        let mut path = Vec::new();
        if code.len() >= 11 && code.is_ascii() {
            for (end, zeros) in [(2, 9), (5, 6), (8, 3)] {
                if !code[end..end + 3].bytes().all(|c| c == b'0') {
                    let parent = format!("{}{}", &code[..end], "0".repeat(zeros));
                    if let Some(c) = self.cities.get(&parent) {
                        if !path.contains(&c.name.as_str()) {
                            path.push(c.name.as_str());
                        }
                    }
                }
            }
        }
        let name = self.cities.get(code).map_or(code, |c| c.name.as_str());
        if !path.contains(&name) {
            path.push(name);
        }
        path.join(" -> ")
    }
    pub fn city_search(&self, query: &str, limit: usize) -> Vec<(&str, &City)> {
        let q = normalize(query);
        if q.is_empty() {
            return vec![];
        }
        let tokens: Vec<_> = q.split_whitespace().collect();
        self.suggestions
            .iter()
            .filter(|(_, n)| tokens.iter().all(|s| n.contains(s)))
            .take(if limit == 0 { usize::MAX } else { limit })
            .map(|(code, _)| (code.as_str(), &self.cities[code]))
            .collect()
    }
    pub fn known_type(&self, kind: &str) -> bool {
        self.types.contains_key(kind)
    }
    pub fn find(&self, code: &str, formula: &Formula, limit: usize) -> Vec<Address> {
        self.find_filtered(code, formula, limit, &[])
    }
    pub fn find_filtered(
        &self,
        code: &str,
        formula: &Formula,
        limit: usize,
        filter: &[String],
    ) -> Vec<Address> {
        let kinds: Vec<_> = filter
            .iter()
            .filter_map(|s| self.types.get(s).copied())
            .collect();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let p = prefix(code);
        if p.is_empty() {
            return out;
        }
        'outer: for (k, c) in self
            .cities
            .range::<str, _>((std::ops::Bound::Included(p), std::ops::Bound::Unbounded))
        {
            if !k.starts_with(p) {
                break;
            }
            if !c.kind.is_empty() && !searchable(&c.kind) {
                continue;
            }
            for street in &c.streets {
                if !filter.is_empty() && !kinds.contains(&street.kind) {
                    continue;
                }
                let Some(house) = formula.house(&street.letters) else {
                    continue;
                };
                let Some(id) = self.dictionary.get(house.as_str()) else {
                    continue;
                };
                if street.houses.binary_search(id).is_ok()
                    && seen.insert((
                        c.name.to_lowercase(),
                        street.display.to_lowercase(),
                        house.clone(),
                    ))
                {
                    out.push(Address {
                        city: c.name.clone(),
                        street: street.display.to_string(),
                        house,
                        km: None,
                        location: None,
                    });
                    if limit > 0 && out.len() == limit {
                        break 'outer;
                    }
                }
            }
        }
        out.sort_by(|a, b| (&a.city, &a.street, &a.house).cmp(&(&b.city, &b.street, &b.house)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn competition_addresses_and_street_types() {
        let mut idx = Index::default();
        let mut city = City {
            name: "Москва".into(),
            kind: "г".into(),
            ..Default::default()
        };
        for (name, kind, houses) in [
            ("5-й Донской", "проезд", "21к14,21стр14,21к14А"),
            ("5-й Донской", "пр-кт", "21к14"),
            ("9 Мая", "ул.", "6/7,6/7к2стр1"),
        ] {
            let mut s = Street::new(name, kind, &mut idx.types);
            add_houses(
                &houses.to_lowercase(),
                "",
                &mut idx.dictionary,
                &mut s.houses,
            );
            s.houses.sort_unstable();
            city.streets.push(s);
        }
        idx.cities.insert("77000000000".into(), city);
        let matches = |expr: &str, kind: &str| {
            idx.find_filtered(
                "77000000000",
                &Formula::parse(expr).unwrap(),
                0,
                &crate::street::parse(kind),
            )
        };
        let found = matches("дом X3+1, корп. X5+3", "пр-д");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].house, "21к14");
        assert_eq!(found[0].street, "5-й Донской проезд");
        assert_eq!(matches("21к14", "пр").len(), 2);
        assert!(matches("21к14", "ул").is_empty());
        assert_eq!(matches("X2 / 7", "ул")[0].house, "6/7");
        assert!(matches("7", "ул").is_empty());
        assert_eq!(
            matches("6/7, корпус 2, строение 1", "улица")[0].house,
            "6/7к2стр1"
        );
        assert_eq!(crate::house::display("21ак14стр1"), "21А корп. 14 стр. 1");
    }
}
