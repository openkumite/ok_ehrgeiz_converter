//! The disc's files, the executables' tables and the archives they describe.
use anyhow::{Context, Result, ensure};
use ok_converter_common::{disc::Iso, io::DiscFile};
use std::collections::BTreeMap;

pub const SECTOR: usize = 2352;

pub fn u16le(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}
pub fn i16le(d: &[u8], o: usize) -> i16 {
    u16le(d, o) as i16
}
pub fn u32le(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}
pub fn i32le(d: &[u8], o: usize) -> i32 {
    u32le(d, o) as i32
}

/// Track 1's files: first sector and size of each.
pub struct Files<'a> {
    disc: &'a dyn DiscFile,
    pub files: BTreeMap<String, (u32, u32)>,
}

impl<'a> Files<'a> {
    pub fn open(disc: &'a dyn DiscFile) -> Result<Self> {
        let files = Iso::open(disc)?.files.into_iter().map(|(name, lba, size)| (name, (lba, size))).collect();
        Ok(Files { disc, files })
    }

    /// The file's whole sectors with their headers, as streams need them.
    pub fn sectors(&self, lba: u32, size: u32) -> Result<Vec<u8>> {
        let count = (size / 2048) as u64;
        let d = Iso::open(self.disc)?.raw(lba as u64, count)?;
        ensure!(d.len() == count as usize * SECTOR, "the stream ends past the end of the image");
        Ok(d)
    }

    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        let &(lba, size) = self
            .files
            .get(name)
            .with_context(|| format!("{name} is not on this disc: only Ehrgeiz, USA (SLUS-00809), is supported"))?;
        Iso::open(self.disc)?.read_file(lba, size)
    }
}

/// The fighting game's executable, addressed by RAM address.
pub struct Exe(Vec<u8>);

impl Exe {
    pub fn new(file: Vec<u8>) -> Result<Self> {
        ensure!(file.starts_with(b"PS-X EXE") && u32le(&file, 24) == 0x8001_0000, "unexpected executable");
        Ok(Exe(file[2048..].to_vec()))
    }
    pub fn at(&self, addr: u32) -> &[u8] {
        &self.0[(addr - 0x8001_0000) as usize..]
    }
}

/// Splits an archive using the (sector << 8 | flags, size) table in the executable that reads it.
pub fn archive(exe: &Exe, table: u32, count: usize, bin: &[u8]) -> Result<Vec<Vec<u8>>> {
    let t = exe.at(table);
    (0..count)
        .map(|i| {
            let (start, size) = ((u32le(t, i * 8) >> 8) as usize * 2048, u32le(t, i * 8 + 4) as usize);
            Ok(bin
                .get(start..start + size)
                .with_context(|| {
                    format!("archive entry {i} is out of range: only the USA release (SLUS-00809) is supported")
                })?
                .to_vec())
        })
        .collect()
}

/// Splits a `count, offsets[count + 1], data` container.
pub fn sections(d: &[u8]) -> Result<Vec<&[u8]>> {
    ensure!(d.len() >= 8, "container too short");
    let n = u32le(d, 0) as usize;
    ensure!(n < 1024 && d.len() >= 8 + n * 4, "bad container count {n}");
    (0..n)
        .map(|i| {
            let (a, b) = (u32le(d, 4 + i * 4) as usize, u32le(d, 8 + i * 4) as usize);
            d.get(a..b).with_context(|| format!("bad container section {i}"))
        })
        .collect()
}
