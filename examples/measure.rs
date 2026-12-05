use anyhow::{Context, Result};
use sledopyt_addresses::{formula::Formula, index::Index};
use std::{
    env,
    fs::File,
    hint::black_box,
    io::{BufWriter, Write},
    path::Path,
    time::Instant,
};

fn measure<T>(mut query: impl FnMut() -> T) -> (T, u128, u128) {
    let mut times = Vec::with_capacity(25);
    for _ in 0..25 {
        let start = Instant::now();
        let value = query();
        times.push(start.elapsed().as_micros());
        black_box(value);
    }
    times.sort_unstable();
    (query(), times[12], times[23])
}
fn main() -> Result<()> {
    let output = env::args_os()
        .nth(1)
        .context("pass output directory for comparisons")?;
    let source = env::var("KLADR_SOURCE_PATH").unwrap_or("/data/BASE.7z".into());
    let gar = env::var("GAR_DATA_PATH").unwrap_or("/data/gar_overlay.json".into());
    let t = Instant::now();
    let index = Index::load(Path::new(&source), Some(Path::new(&gar)))?;
    println!(
        "load_ms {} cities {}",
        t.elapsed().as_millis(),
        index.cities.len()
    );
    for (name, code, expr) in [
        ("msk_fixed", "77000000000", "10"),
        ("msk_formula", "77000000000", "1 + 3*x2 - 4*x5"),
        ("spb_formula", "78000000000", "10 + 2*x1 + \"а\""),
    ] {
        let f = Formula::parse(expr)?;
        black_box(index.find(code, &f, 0));
        let (rows, median, p95) = measure(|| index.find(code, &f, 0));
        println!(
            "{name} results {} median_us {median} p95_us {p95}",
            rows.len()
        );
        let mut out = BufWriter::new(File::create(
            Path::new(&output).join(format!("{name}.tsv")),
        )?);
        for row in rows {
            writeln!(out, "{}\t{}\t{}", row.city, row.street, row.house)?;
        }
        out.flush()?;
    }
    black_box(index.city_search("москва", 50));
    let (rows, median, p95) = measure(|| index.city_search("москва", 50));
    println!(
        "cityname results {} median_us {median} p95_us {p95}",
        rows.len()
    );
    Ok(())
}
