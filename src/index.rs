use crate::{
    dbf::{Tables, decode},
    formula::{Formula, StreetName, street_name},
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
    streets: Box<[Street]>,
    houses: Box<[u32]>,
}
struct Street {
    name: u32,
    house_count: usize,
}
impl City {
    fn streets_with_houses(&self) -> impl Iterator<Item = (u32, &[u32])> {
        let mut remaining = self.houses.as_ref();
        self.streets.iter().map(move |street| {
            let (houses, rest) = remaining.split_at(street.house_count);
            remaining = rest;
            (street.name, houses)
        })
    }
}
#[derive(Default)]
struct PendingCity {
    name: String,
    kind: String,
    streets: Vec<PendingStreet>,
}
struct PendingStreet {
    name: u32,
    houses: Vec<u32>,
}
impl PendingCity {
    fn finish(mut self) -> City {
        for street in &mut self.streets {
            street.houses.sort_unstable();
            street.houses.dedup();
        }
        self.streets.retain(|street| !street.houses.is_empty());
        let total = self.streets.iter().map(|street| street.houses.len()).sum();
        let mut houses = Vec::with_capacity(total);
        let streets = self
            .streets
            .into_iter()
            .map(|street| {
                let house_count = street.houses.len();
                houses.extend(street.houses);
                Street {
                    name: street.name,
                    house_count,
                }
            })
            .collect();
        City {
            name: self.name,
            kind: self.kind,
            streets,
            houses: houses.into_boxed_slice(),
        }
    }
}

struct Suggestion {
    code: Box<str>,
    // Byte offset immediately after the separator in suggestion_names.
    end: usize,
}
struct StreetInfo {
    display: Box<str>,
    letters: StreetName,
    kind: u16,
}
// Only used while loading. Keep the original kind spelling for display and
// for numeric street-name inflection, even when two kinds share a filter.
#[derive(Default)]
struct StreetNames(HashMap<Box<str>, HashMap<Box<str>, u32>>);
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
    records: Vec<(Box<str>, Option<crate::house::Parts>)>,
    components: crate::house::Components,
    by_number: HashMap<crate::house::Component, Vec<u32>>,
    names: Vec<StreetInfo>,
    suggestions: Vec<Suggestion>,
    suggestion_names: String,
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
    if code.len() != 11 || !code.bytes().all(|c| c.is_ascii_digit()) {
        return code;
    }
    for end in [2, 5, 8] {
        if code[end..].bytes().all(|b| b == b'0') {
            return &code[..end];
        }
    }
    code
}
pub fn searchable(kind: &str) -> bool {
    let s = kind.trim().to_lowercase().replace(['.', ' ', '-', '_'], "");
    matches!(
        s.as_str(),
        "г" | "город"
            | "пгт"
            | "рп"
            | "дп"
            | "кп"
            | "гп"
            | "п"
            | "д"
            | "с"
            | "поселок"
            | "посёлок"
            | "село"
            | "деревня"
            | "рабочийпоселок"
            | "рабочийпосёлок"
            | "дачныйпоселок"
            | "дачныйпосёлок"
            | "курортныйпоселок"
            | "курортныйпосёлок"
            | "поселокгородскоготипа"
            | "посёлокгородскоготипа"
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
        .replace('ё', "е")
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
    fn street(&mut self, name: &str, kind: &str, names: &mut StreetNames) -> PendingStreet {
        let by_name = if let Some(by_name) = names.0.get_mut(kind) {
            by_name
        } else {
            names.0.entry(kind.into()).or_default()
        };
        let id = if let Some(id) = by_name.get(name) {
            *id
        } else {
            let canonical = crate::street::canonical(&kind.to_lowercase()).into_owned();
            let next = u16::try_from(self.types.len()).expect("too many street types");
            let kind_id = *self.types.entry(canonical).or_insert(next);
            let id = u32::try_from(self.names.len()).expect("too many street names");
            self.names.push(StreetInfo {
                display: format!("{name} {kind}").trim().into(),
                letters: street_name(name, kind),
                kind: kind_id,
            });
            by_name.insert(name.into(), id);
            id
        };
        PendingStreet {
            name: id,
            houses: Vec::new(),
        }
    }

    pub fn load(source: &Path, overlay: Option<&Path>) -> Result<Self> {
        let tables = Tables::open(source)?;
        let mut cities = Vec::<PendingCity>::new();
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
                    cities.push(PendingCity::default());
                    cities.len() - 1
                });
                cities[id].name = name;
                cities[id].kind = k.trim().into();
                Ok(())
            },
        )?;
        let mut idx = Index::default();
        let mut names = StreetNames::default();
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
                        cities.push(PendingCity {
                            name: citycode.into(),
                            ..Default::default()
                        });
                        city_ids.insert(citycode.into(), id);
                        id
                    }
                };
                let streets = &mut cities[id].streets;
                street_ids.insert(code[..17].try_into()?, (id, streets.len()));
                streets.push(idx.street(decode(name).trim(), decode(kind).trim(), &mut names));
                Ok(())
            },
        )?;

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
                                &mut idx.dictionary,
                                &mut cities[c].streets[s].houses,
                            );
                        } else {
                            add_houses(
                                &text.to_lowercase(),
                                &corpus,
                                &mut idx.dictionary,
                                &mut cities[c].streets[s].houses,
                            );
                        }
                    }
                }
                Ok(())
            },
        )?;
        drop(street_ids);
        let mut pending = BTreeMap::new();
        for (code, id) in city_ids {
            pending.insert(code, std::mem::take(&mut cities[id]));
        }
        drop(cities);
        if let Some(path) = overlay {
            match File::open(path) {
                Ok(f) => idx.merge(
                    serde_json::from_reader(BufReader::new(f)).context("GAR overlay JSON")?,
                    &mut names,
                    &mut pending,
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!("GAR overlay is not available yet, continuing with KLADR")
                }
                Err(e) => return Err(e.into()),
            }
        }
        drop(names);
        idx.names.shrink_to_fit();
        let mut counts = HashMap::<Box<str>, usize>::new();
        for (code, city) in pending {
            // Count all registered streets for suggestions, including those without houses.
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
            idx.cities.insert(code, city.finish());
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
        idx.suggestions.reserve_exact(suggestions.len());
        for (code, city) in suggestions {
            idx.suggestion_names.push_str(&normalize(&city.name));
            idx.suggestion_names.push('\n');
            idx.suggestions.push(Suggestion {
                code: code.as_str().into(),
                end: idx.suggestion_names.len(),
            });
        }
        idx.suggestion_names.shrink_to_fit();
        idx.index_house_parts();
        Ok(idx)
    }
    fn index_house_parts(&mut self) {
        let mut labels: Vec<_> = self.dictionary.iter().collect();
        labels.sort_unstable_by_key(|(_, id)| **id);
        self.records.reserve_exact(labels.len());
        for (label, &id) in labels {
            let parts = self.components.parse_label(label);
            if let Some(p) = &parts {
                self.by_number.entry(p.base).or_default().push(id);
            }
            self.records.push((label.clone(), parts));
        }
    }
    fn merge(
        &mut self,
        overlay: Overlay,
        names: &mut StreetNames,
        pending: &mut BTreeMap<String, PendingCity>,
    ) {
        for region in overlay.regions {
            let code = region.code.trim();
            if code.is_empty() {
                continue;
            }
            let name = region.name.trim();
            let mut city = PendingCity {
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
                let mut street = self.street(st.name.trim(), st.kind.trim(), names);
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
                pending.insert(code.into(), city);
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
        let roots: Vec<_> = tokens
            .iter()
            .map(|t| {
                ["ий", "ый", "ая", "ое", "ые", "ой"]
                    .iter()
                    .find_map(|ending| t.strip_suffix(ending))
                    .filter(|root| root.chars().count() >= 5)
                    .unwrap_or(t)
            })
            .collect();
        // Locate the most selective token across the packed names in one pass.
        // Normalized tokens cannot contain the newline separating adjacent names.
        let needle = *roots
            .iter()
            .max_by_key(|r| r.len())
            .expect("nonempty query");
        let mut hits = self.suggestion_names.match_indices(needle).peekable();
        let mut matches = Vec::new();
        let mut start = 0;
        for entry in &self.suggestions {
            let name_start = start;
            start = entry.end;
            let Some(&(offset, _)) = hits.peek() else {
                break;
            };
            if offset >= entry.end {
                continue;
            }
            while hits.next_if(|(at, _)| *at < entry.end).is_some() {}
            let name = &self.suggestion_names[name_start..entry.end - 1];
            if !roots
                .iter()
                .all(|root| *root == needle || name.contains(root))
            {
                continue;
            }
            let whole = name.split_whitespace().next().unwrap_or("");
            let rank = if whole == q {
                0
            } else if roots.len() == 1 && whole.starts_with(roots[0]) {
                1
            } else if tokens.iter().all(|t| name.contains(t)) {
                2
            } else {
                3
            };
            matches.push((rank, entry.code.as_ref()));
        }
        matches.sort_by_key(|(rank, _)| *rank);
        matches
            .into_iter()
            .take(if limit == 0 { usize::MAX } else { limit })
            .map(|(_, code)| (code, &self.cities[code]))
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
        let mut patterns = HashMap::new();
        'outer: for (k, c) in self
            .cities
            .range::<str, _>((std::ops::Bound::Included(p), std::ops::Bound::Unbounded))
        {
            if !k.starts_with(p) {
                break;
            }
            if (code.starts_with("gar") && k.as_str() != code)
                || (!c.kind.is_empty() && !searchable(&c.kind))
            {
                continue;
            }
            for (name, houses) in c.streets_with_houses() {
                let info = &self.names[name as usize];
                if !filter.is_empty() && !kinds.contains(&info.kind) {
                    continue;
                }
                let Some(house) = formula.house_for(&info.letters) else {
                    continue;
                };
                let (pattern, exact) = patterns.entry(house).or_insert_with_key(|house| {
                    (
                        self.components.parse_query(house),
                        self.dictionary.get(house.as_str()).copied(),
                    )
                });
                let exact = *exact;
                let mut matched = Vec::new();
                let mut consider = |id: u32| {
                    let (_, p) = &self.records[id as usize];
                    let rank = if Some(id) == exact {
                        Some(0)
                    } else {
                        pattern
                            .as_ref()
                            .zip(p.as_ref())
                            .and_then(|(want, actual)| want.match_rank(actual, formula.multiple))
                    };
                    if let Some(rank) = rank {
                        matched.push((rank, id));
                    }
                };
                if let Some(bucket) = pattern
                    .as_ref()
                    .filter(|_| !formula.multiple)
                    .and_then(|p| self.by_number.get(&p.base))
                    .filter(|ids| ids.len() < houses.len())
                {
                    for &id in bucket {
                        if houses.binary_search(&id).is_ok() {
                            consider(id);
                        }
                    }
                    // Rare nonstandard registry labels are still searchable verbatim.
                    if let Some(id) = exact.filter(|&id| {
                        self.records[id as usize].1.is_none() && houses.binary_search(&id).is_ok()
                    }) {
                        consider(id);
                    }
                } else {
                    for &id in houses {
                        consider(id);
                    }
                }
                if formula.largest_even_corpus {
                    let corpus = |id: u32| {
                        self.records[id as usize]
                            .1
                            .as_ref()
                            .and_then(|p| p.even_corpus())
                    };
                    let largest = matched.iter().filter_map(|&(_, id)| corpus(id)).max();
                    matched.retain(|&(_, id)| largest.is_some() && corpus(id) == largest);
                }
                let fallback = !matched.iter().any(|(rank, _)| *rank < 2);
                for (rank, id) in matched {
                    if rank == 2 && !fallback {
                        continue;
                    }
                    let label = &self.records[id as usize].0;
                    if seen.insert((c.name.to_lowercase(), info.display.to_lowercase(), id)) {
                        out.push(Address {
                            city: c.name.clone(),
                            street: info.display.to_string(),
                            house: label.to_string(),
                            km: None,
                            location: None,
                        });
                        if limit > 0 && out.len() == limit {
                            break 'outer;
                        }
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
    fn numerator_and_explicit_address_parts() {
        let mut idx = Index::default();
        let mut city = PendingCity {
            name: "Шатура".into(),
            kind: "г".into(),
            ..Default::default()
        };
        let mut st = idx.street("Московская", "ул", &mut StreetNames::default());
        add_houses(
            "5,5/2,5/3стр2,5/4ак1,2/5,51/2,10астр1,4,4к2,4к6,4к7,влд6,влд7/15,10,влд10",
            "",
            &mut idx.dictionary,
            &mut st.houses,
        );
        st.houses.sort_unstable();
        city.streets.push(st);
        idx.cities.insert("50000000000".into(), city.finish());
        idx.index_house_parts();
        let homes = |q| {
            idx.find("50000000000", &Formula::parse(q).unwrap(), 0)
                .into_iter()
                .map(|a| a.house)
                .collect::<Vec<_>>()
        };
        assert_eq!(homes("X6+2"), ["5", "5/2", "5/3стр2", "5/4ак1"]);
        assert_eq!(homes("5 с дробным номером, стр. 2"), ["5/3стр2"]);
        assert_eq!(homes("5/2"), ["5/2"]);
        assert_eq!(homes("5/4а,корп.1"), ["5/4ак1"]);
        assert_eq!(homes("10А"), ["10астр1"]);
        assert_eq!(homes("4 с наибольшим чётным корпусом"), ["4к6"]);
        assert_eq!(homes("корпус 7"), ["4к7"]);
        assert!(homes("5, корп. 7").is_empty());
        assert_eq!(homes("6"), ["влд6"]);
        assert_eq!(homes("владение 7"), ["влд7/15"]);
        assert_eq!(homes("вл. 10"), ["влд10"]);
        assert_eq!(crate::house::display("влд7/15"), "вл. 7/15");
    }
    #[test]
    fn competition_addresses_and_street_types() {
        let mut idx = Index::default();
        let mut city = PendingCity {
            name: "Москва".into(),
            kind: "г".into(),
            ..Default::default()
        };
        let mut names = StreetNames::default();
        for (name, kind, houses) in [
            ("5-й Донской", "проезд", "21к14,21стр14,21к14А"),
            ("5-й Донской", "пр-кт", "21к14"),
            ("9 Мая", "ул.", "6/7,6/7к2стр1,6а,6литб,6ак14,6к14"),
        ] {
            let mut s = idx.street(name, kind, &mut names);
            add_houses(
                &houses.to_lowercase(),
                "",
                &mut idx.dictionary,
                &mut s.houses,
            );
            s.houses.sort_unstable();
            city.streets.push(s);
        }
        idx.cities.insert("77000000000".into(), city.finish());
        idx.index_house_parts();
        let matches = |expr: &str, kind: &str| {
            idx.find_filtered(
                "77000000000",
                &Formula::parse(expr).unwrap_or_else(|e| panic!("{expr}: {e}")),
                0,
                &crate::street::parse(kind),
            )
        };
        assert_eq!(matches("X2 (с дробью)", "ул")[0].house, "6/7");
        assert_eq!(matches("X2 с дробью", "ул")[0].house, "6/7");
        assert!(
            matches("X2 с номером корпуса", "ул")
                .iter()
                .any(|a| a.house == "6к14")
        );
        assert_eq!(matches("АБ → кратно X2+1, литера X1", "ул")[0].house, "6а");
        assert_eq!(matches("кратно 3, литера Б", "ул")[0].house, "6литб");
        assert!(matches("кратно 4, литера Б", "ул").is_empty());
        assert!(matches("А → кратно X1, литера X2", "ул").is_empty());
        assert!(matches("кратно 0, литера Б", "ул").is_empty());
        assert!(Formula::parse("кратно *, корпус 1").is_err());
        let found = matches("дом X3+1, корп. X5+3", "пр-д");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].house, "21к14");
        assert_eq!(found[0].street, "5-й Донской проезд");
        assert_eq!(matches("21к14", "пр").len(), 2);
        assert!(matches("21к14", "ул").is_empty());
        assert_eq!(matches("X2 / 7", "ул")[0].house, "6/7");
        assert!(matches("7", "ул").is_empty());
        assert_eq!(matches("дом X2 с литерой", "ул").len(), 2);
        assert_eq!(matches("6, литера А", "ул")[0].house, "6а");
        assert_eq!(matches("6, литера A", "ул")[0].house, "6а");
        assert_eq!(matches("6 с литерой, корпус 14", "ул")[0].house, "6ак14");
        assert_eq!(matches("6Б", "ул")[0].house, "6литб");
        assert_eq!(prefix("50000060000"), "50000060");
        assert_eq!(prefix("gar77-120"), "gar77-120");
        for kind in ["пгт", "рп", "дп", "кп", "рабочий посёлок"] {
            assert!(searchable(kind));
        }
        assert_eq!(
            matches("6/7, корпус 2, строение 1", "улица")[0].house,
            "6/7к2стр1"
        );
        assert_eq!(crate::house::display("21ак14стр1"), "21А корп. 14 стр. 1");
    }
}
