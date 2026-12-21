//! Just enough of the zip format for APKs and the toolchain downloads: list and read
//! entries, extract everything, and add files to an existing archive.
//!
//! A zip file is a run of entries (each a local header followed by its data), then a
//! central directory listing every entry and where it starts, then an "end of central
//! directory" record saying where the directory is. Adding files therefore means:
//! keep the entries, write the new ones after them, then write the old directory plus
//! the new entries' records and a new end record. Nothing already there moves.
//!
//! Zip64 (archives or entries over 4 GB, or more than 65,535 entries) isn't supported;
//! nothing built or downloaded here comes close.

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path};

use anyhow::{Context, Result, bail, ensure};
use flate2::Crc;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

const LOCAL_HEADER: u32 = 0x0403_4b50;
const CENTRAL_HEADER: u32 = 0x0201_4b50;
const END_RECORD: u32 = 0x0605_4b50;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

/// One entry, as the central directory describes it.
pub struct Entry {
    pub name: String,
    method: u16,
    crc: u32,
    compressed_size: u32,
    size: u32,
    local_offset: u32,
    /// The upper 16 bits hold Unix permissions when the zip was made on Unix.
    external_attrs: u32,
    made_on_unix: bool,
}

/// A zip file read into memory.
pub struct Archive {
    data: Vec<u8>,
    pub entries: Vec<Entry>,
    /// Where the central directory starts and how long it is.
    directory: std::ops::Range<usize>,
}

/// Little-endian readers that fail instead of panicking when the data is too short.
fn u16_at(data: &[u8], at: usize) -> Result<u16> {
    let bytes = data.get(at..at + 2).context("zip is cut short")?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], at: usize) -> Result<u32> {
    let bytes = data.get(at..at + 4).context("zip is cut short")?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self> {
        let data = fs::read(path).with_context(|| format!("can't read {}", path.display()))?;
        Self::parse(data).with_context(|| format!("{} isn't a zip file I can read", path.display()))
    }

    fn parse(data: Vec<u8>) -> Result<Self> {
        // The end record is 22 bytes plus a comment of up to 65,535, so search backwards
        // through at most that much for its signature. A real one's comment ends exactly
        // at the end of the file, which rules out the same 4 bytes inside a comment.
        let earliest = data.len().saturating_sub(22 + 0xFFFF);
        let end = (earliest..=data.len().saturating_sub(22))
            .rev()
            .find(|&at| {
                u32_at(&data, at).is_ok_and(|sig| sig == END_RECORD)
                    && u16_at(&data, at + 20)
                        .is_ok_and(|comment| at + 22 + usize::from(comment) == data.len())
            })
            .context("no end-of-directory record")?;
        let count = u16_at(&data, end + 10)?;
        let dir_size = u32_at(&data, end + 12)?;
        let dir_start = u32_at(&data, end + 16)?;
        ensure!(
            count != 0xFFFF && dir_start != 0xFFFF_FFFF,
            "zip64 archives aren't supported"
        );
        let directory = dir_start as usize..dir_start as usize + dir_size as usize;
        ensure!(
            directory.end <= end,
            "the central directory runs past its end"
        );

        let mut entries = Vec::with_capacity(count.into());
        let mut at = directory.start;
        for _ in 0..count {
            ensure!(
                u32_at(&data, at)? == CENTRAL_HEADER,
                "bad central directory entry"
            );
            let name_len = usize::from(u16_at(&data, at + 28)?);
            let extra_len = usize::from(u16_at(&data, at + 30)?);
            let comment_len = usize::from(u16_at(&data, at + 32)?);
            let name_bytes = data
                .get(at + 46..at + 46 + name_len)
                .context("zip is cut short")?;
            entries.push(Entry {
                name: String::from_utf8_lossy(name_bytes).into_owned(),
                made_on_unix: data[at + 5] == 3,
                method: u16_at(&data, at + 10)?,
                crc: u32_at(&data, at + 16)?,
                compressed_size: u32_at(&data, at + 20)?,
                size: u32_at(&data, at + 24)?,
                external_attrs: u32_at(&data, at + 38)?,
                local_offset: u32_at(&data, at + 42)?,
            });
            at += 46 + name_len + extra_len + comment_len;
        }
        Ok(Self {
            data,
            entries,
            directory,
        })
    }

    /// An entry's uncompressed contents, checked against its CRC-32.
    pub fn read(&self, entry: &Entry) -> Result<Vec<u8>> {
        let at = entry.local_offset as usize;
        ensure!(
            u32_at(&self.data, at)? == LOCAL_HEADER,
            "{}: bad local header",
            entry.name
        );
        // The local header has its own name and extra-field lengths, which can differ
        // from the central directory's (zipalign pads the extra field), so read them here.
        let start = at
            + 30
            + usize::from(u16_at(&self.data, at + 26)?)
            + usize::from(u16_at(&self.data, at + 28)?);
        let raw = self
            .data
            .get(start..start + entry.compressed_size as usize)
            .with_context(|| format!("{}: data is cut short", entry.name))?;
        let contents = match entry.method {
            STORED => raw.to_vec(),
            DEFLATED => {
                // The header's size is only trusted as far as reading one byte past it,
                // so a damaged header can't make this inflate (or reserve) gigabytes.
                let mut out = Vec::with_capacity((entry.size as usize).min(1 << 26));
                DeflateDecoder::new(raw)
                    .take(u64::from(entry.size) + 1)
                    .read_to_end(&mut out)?;
                out
            }
            other => bail!("{}: compression method {other} isn't supported", entry.name),
        };
        ensure!(
            contents.len() == entry.size as usize,
            "{}: size doesn't match its header, the file is damaged",
            entry.name
        );
        let mut crc = Crc::new();
        crc.update(&contents);
        ensure!(
            crc.sum() == entry.crc,
            "{}: CRC mismatch, the file is damaged",
            entry.name
        );
        Ok(contents)
    }

    /// Extracts every entry under `dest`. Entry names are checked first, so a name like
    /// `../../x` can't write outside `dest` (the "zip slip" problem).
    pub fn extract_all(&self, dest: &Path) -> Result<()> {
        for entry in &self.entries {
            let relative = Path::new(&entry.name);
            ensure!(
                relative
                    .components()
                    .all(|c| matches!(c, Component::Normal(_))),
                "refusing to extract {:?}: it points outside the folder",
                entry.name
            );
            let path = dest.join(relative);
            // A Unix symlink would be written as a plain file holding the link's target.
            // The build uses none, and following one could lead outside `dest`.
            if entry.made_on_unix && (entry.external_attrs >> 16) & 0o170_000 == 0o120_000 {
                continue;
            }
            if entry.name.ends_with('/') {
                fs::create_dir_all(&path)?;
                continue;
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, self.read(entry)?)
                .with_context(|| format!("can't write {}", path.display()))?;
            #[cfg(unix)]
            if entry.made_on_unix {
                use std::os::unix::fs::PermissionsExt;
                let mode = (entry.external_attrs >> 16) & 0o777;
                if mode != 0 {
                    fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
                }
            }
        }
        Ok(())
    }
}

/// Adds files to the zip at `zip_path`, compressed with deflate. Each pair is the name
/// inside the zip and the file to read. Dates are fixed at 1980-01-01, the earliest a
/// zip can hold, so the same inputs always give the same bytes.
pub fn append(zip_path: &Path, files: &[(String, &Path)]) -> Result<()> {
    let archive = Archive::open(zip_path)?;
    let mut out = archive.data[..archive.directory.start].to_vec();
    let mut new_records = Vec::new();

    for (name, source) in files {
        let contents =
            fs::read(source).with_context(|| format!("can't read {}", source.display()))?;
        let mut crc = Crc::new();
        crc.update(&contents);
        let mut encoder = DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(&contents)?;
        let compressed = encoder.finish()?;

        let offset = u32::try_from(out.len()).context("zip would pass 4 GB")?;
        let size = u32::try_from(contents.len()).context("file is over 4 GB")?;
        let compressed_size = u32::try_from(compressed.len()).context("file is over 4 GB")?;
        let name_len = u16::try_from(name.len()).context("name too long")?;
        // Names are stored without the UTF-8 flag, which is only right for ASCII.
        ensure!(
            name.is_ascii(),
            "{name}: zip names here must be plain ASCII"
        );
        // Fields shared by the local header and the central directory record:
        // version needed 2.0, no flags, deflate, time 00:00, date 1980-01-01, CRC, sizes.
        let mut common = Vec::with_capacity(26);
        for field in [20u16, 0, DEFLATED, 0, 0x0021] {
            common.extend_from_slice(&field.to_le_bytes());
        }
        for field in [crc.sum(), compressed_size, size] {
            common.extend_from_slice(&field.to_le_bytes());
        }
        common.extend_from_slice(&name_len.to_le_bytes());
        common.extend_from_slice(&0u16.to_le_bytes()); // no extra field

        out.extend_from_slice(&LOCAL_HEADER.to_le_bytes());
        out.extend_from_slice(&common);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&compressed);

        new_records.extend_from_slice(&CENTRAL_HEADER.to_le_bytes());
        new_records.extend_from_slice(&20u16.to_le_bytes()); // made by: version 2.0, MS-DOS
        new_records.extend_from_slice(&common);
        // comment length (2), disk number (2), internal (2) and external (4) attributes
        new_records.extend_from_slice(&[0; 10]);
        new_records.extend_from_slice(&offset.to_le_bytes());
        new_records.extend_from_slice(name.as_bytes());
    }

    let directory_start = u32::try_from(out.len()).context("zip would pass 4 GB")?;
    out.extend_from_slice(&archive.data[archive.directory.clone()]);
    out.extend_from_slice(&new_records);
    let directory_size = u32::try_from(out.len()).context("zip would pass 4 GB")? - directory_start;
    let count =
        u16::try_from(archive.entries.len() + files.len()).context("too many entries for a zip")?;

    out.extend_from_slice(&END_RECORD.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // this disk, disk where the directory starts
    out.extend_from_slice(&count.to_le_bytes()); // entries on this disk
    out.extend_from_slice(&count.to_le_bytes()); // entries in all
    out.extend_from_slice(&directory_size.to_le_bytes());
    out.extend_from_slice(&directory_start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // no comment
    fs::write(zip_path, out).with_context(|| format!("can't write {}", zip_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_then_read_back() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("xtask-zip-test-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let (a, b, zip) = (dir.join("a.txt"), dir.join("b.bin"), dir.join("t.zip"));
        fs::write(&a, "hello hello hello")?;
        fs::write(&b, (0..=255u8).cycle().take(10_000).collect::<Vec<_>>())?;
        // An empty zip is just an end record.
        let mut empty = END_RECORD.to_le_bytes().to_vec();
        empty.extend_from_slice(&[0; 18]);
        fs::write(&zip, empty)?;

        append(&zip, &[("a.txt".into(), a.as_path())])?;
        append(&zip, &[("lib/x/b.bin".into(), b.as_path())])?;
        let archive = Archive::open(&zip)?;
        let names: Vec<_> = archive.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a.txt", "lib/x/b.bin"]);
        assert_eq!(archive.read(&archive.entries[0])?, fs::read(&a)?);
        assert_eq!(archive.read(&archive.entries[1])?, fs::read(&b)?);

        let out = dir.join("out");
        archive.extract_all(&out)?;
        assert_eq!(fs::read(out.join("lib/x/b.bin"))?, fs::read(&b)?);
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn refuses_names_outside_the_folder() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("xtask-zip-slip-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let (src, zip) = (dir.join("s.txt"), dir.join("t.zip"));
        fs::write(&src, "x")?;
        let mut empty = END_RECORD.to_le_bytes().to_vec();
        empty.extend_from_slice(&[0; 18]);
        fs::write(&zip, empty)?;
        append(&zip, &[("../escaped.txt".into(), src.as_path())])?;
        assert!(Archive::open(&zip)?.extract_all(&dir.join("out")).is_err());
        assert!(!dir.join("escaped.txt").exists());
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
