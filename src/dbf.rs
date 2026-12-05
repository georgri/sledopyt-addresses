use anyhow::{Context, Result, anyhow, ensure};
use encoding_rs::IBM866;
use std::{
    borrow::Cow,
    fs::{self, File},
    io::{BufReader, Read, Seek, SeekFrom},
    ops::Range,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::TempDir;

pub struct Tables {
    dir: PathBuf,
    _scratch: Option<TempDir>,
}

impl Tables {
    pub fn open(path: &Path) -> Result<Self> {
        if path.is_dir() {
            return Ok(Self {
                dir: path.into(),
                _scratch: None,
            });
        }
        ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("7z")),
            "expected DBF directory or BASE.7z"
        );
        let scratch = tempfile::tempdir()?;
        let out = format!("-o{}", scratch.path().display());
        let mut command = Command::new("7z");
        command
            .args(["e", "-y", "-r", "-ssc-", "-bd", &out])
            .arg(path.canonicalize()?)
            .args(["KLADR.DBF", "STREET.DBF", "DOMA.DBF"])
            .stdout(Stdio::null());
        ensure!(
            command
                .status()
                .context("extracting KLADR with 7z")?
                .success(),
            "7z extraction failed"
        );
        Ok(Self {
            dir: scratch.path().into(),
            _scratch: Some(scratch),
        })
    }
    pub fn rows<const N: usize>(
        &self,
        table: &str,
        fields: [&str; N],
        mut visit: impl FnMut([&[u8]; N]) -> Result<()>,
    ) -> Result<()> {
        let file = fs::read_dir(&self.dir)?
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(table))
            .with_context(|| format!("missing {table}"))?;
        let mut input = BufReader::with_capacity(256 * 1024, File::open(file.path())?);
        let mut header = [0; 32];
        input.read_exact(&mut header)?;
        let rows = u32::from_le_bytes(header[4..8].try_into()?);
        let header_len = u16::from_le_bytes(header[8..10].try_into()?) as usize;
        let row_len = u16::from_le_bytes(header[10..12].try_into()?) as usize;
        ensure!(
            header_len >= 33 && row_len > 1,
            "invalid {table} DBF header"
        );
        let mut ranges: [Option<Range<usize>>; N] = std::array::from_fn(|_| None);
        let mut offset = 1;
        for _ in 0..(header_len - 33) / 32 {
            let mut field = [0; 32];
            input.read_exact(&mut field)?;
            let name = std::str::from_utf8(
                &field[..field[..11].iter().position(|v| *v == 0).unwrap_or(11)],
            )?;
            let end = offset + field[16] as usize;
            ensure!(end <= row_len, "invalid DBF field width");
            if let Some(i) = fields
                .iter()
                .position(|s| s.trim_start_matches('?') == name)
            {
                ranges[i] = Some(offset..end);
            }
            offset = end;
        }
        for (i, key) in fields.iter().enumerate() {
            if key.starts_with('?') && ranges[i].is_none() {
                ranges[i] = Some(0..0);
            }
        }
        ensure!(
            ranges.iter().all(Option::is_some),
            "missing column in {table}"
        );
        let ranges = ranges.map(Option::unwrap);
        input.seek(SeekFrom::Start(header_len as u64))?;
        let mut row = vec![0; row_len];
        for _ in 0..rows {
            input
                .read_exact(&mut row)
                .map_err(|e| anyhow!("{table}: {e}"))?;
            // go-dbf indexed every physical row, including deletion-marked records.
            visit(std::array::from_fn(|i| row[ranges[i].clone()].trim_ascii()))?;
        }
        Ok(())
    }
}

pub fn decode(bytes: &[u8]) -> Cow<'_, str> {
    IBM866.decode_without_bom_handling(bytes).0
}
