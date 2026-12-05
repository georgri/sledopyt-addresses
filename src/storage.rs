use anyhow::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufReader, BufWriter, Write},
    path::Path,
};

pub fn read<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match File::open(path) {
        Ok(f) => serde_json::from_reader(BufReader::new(f))
            .with_context(|| format!("invalid JSON in {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}
pub fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    if let Ok(meta) = fs::metadata(path) {
        tmp.as_file().set_permissions(meta.permissions())?;
    }
    {
        let mut out = BufWriter::new(tmp.as_file_mut());
        serde_json::to_writer(&mut out, value)?;
        out.flush()?;
    }
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}
pub type Choices = HashMap<i64, Vec<String>>;
pub fn choices(path: &Path) -> Result<Choices> {
    let raw: HashMap<String, serde_json::Value> = read(path)?;
    let mut result = Choices::new();
    for (key, value) in raw {
        let Ok(user) = key.parse() else { continue };
        let list = match value {
            serde_json::Value::String(s) => vec![s],
            v => serde_json::from_value::<Vec<String>>(v).unwrap_or_default(),
        };
        let mut seen = HashSet::new();
        let cities: Vec<_> = list
            .into_iter()
            .filter(|s| !s.is_empty() && seen.insert(s.clone()))
            .collect();
        if !cities.is_empty() {
            result.insert(user, cities);
        }
    }
    Ok(result)
}
