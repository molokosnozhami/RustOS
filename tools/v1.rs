//! Read-only RustFS v1 importer. No guest code or writes to the original image.
use crate::fs::{crc, valid_name, Blocks, Result, Sector, VOLUME};
use std::fs::File;
const DISK_SECTORS: u64 = 16384;

pub const SLOTS: usize = 128;

pub const MAX_FILE: usize = 60 * 512;
const ROOT: u8 = 255;
const DIR: u8 = 1;
const FILE_A: u8 = 2;
const FILE_B: u8 = 3;
const CATALOG: [u64; 2] = [129, 146];
const DATA: u64 = 192;
const BAD: &str = "invalid RustFS volume";

// Layout per slot: kind, parent, length (LE16), CRC32 (LE32), zero-padded name.
type Entry = [u8; 64];
type Table = [Entry; SLOTS];

fn label() -> Sector {
    let mut sector = [0; 512];
    sector[..8].copy_from_slice(b"RUSTFS01");
    sector[8..12].copy_from_slice(&(DISK_SECTORS as u32).to_le_bytes());
    sector
}

fn header(table: &Table, generation: u64) -> Sector {
    let mut sector = [0; 512];
    sector[..8].copy_from_slice(b"RUSTCAT1");
    sector[8..16].copy_from_slice(&generation.to_le_bytes());
    sector[16..20].copy_from_slice(&crc(table.as_flattened()).to_le_bytes());
    let sum = crc(&sector[..20]);
    sector[20..24].copy_from_slice(&sum.to_le_bytes());
    sector
}

fn name(entry: &Entry) -> &[u8] {
    entry[8..].split(|&b| b == 0).next().unwrap()
}

fn length(entry: &Entry) -> usize {
    u16::from_le_bytes([entry[2], entry[3]]) as usize
}

fn data_lba(id: u8, bank: u8) -> u64 {
    DATA + (2 * id as u64 + (bank - FILE_A) as u64) * (MAX_FILE as u64 / 512)
}

fn valid_table(table: &Table) -> bool {
    for (id, e) in table.iter().enumerate() {
        if e[0] == 0 {
            continue;
        }
        if e[0] > FILE_B
            || !valid_name(name(e))
            || length(e) > MAX_FILE
            || (e[0] == DIR && length(e) != 0)
        {
            return false;
        }
        if table[..id]
            .iter()
            .any(|other| other[0] != 0 && other[1] == e[1] && name(other) == name(e))
        {
            return false;
        }
        let mut p = e[1];
        for _ in 0..SLOTS {
            if p == ROOT {
                break;
            }
            if p as usize >= SLOTS || table[p as usize][0] != DIR {
                return false;
            }
            p = table[p as usize][1];
        }
        if p != ROOT {
            return false;
        }
    }
    true
}

fn read_catalog(disk: &mut impl Blocks, base: u64, table: &mut Table) -> Result<u64> {
    let mut sector = [0; 512];
    disk.read(base, &mut sector)?;
    let generation = u64::from_le_bytes(sector[8..16].try_into().unwrap());
    for (i, block) in table
        .as_flattened_mut()
        .as_chunks_mut::<512>()
        .0
        .iter_mut()
        .enumerate()
    {
        disk.read(base + 1 + i as u64, block)?;
    }
    Ok(
        if sector == header(table, generation) && valid_table(table) {
            generation
        } else {
            0
        },
    )
}

pub fn import(
    source: &mut File,
    target: &mut crate::fs::Volume<&mut File>,
) -> Result<Vec<(Vec<u8>, Option<Vec<u8>>)>> {
    let mut tag = [0; 512];
    source.read(VOLUME, &mut tag)?;
    if tag != label() || source.metadata().map_err(|_| BAD)?.len() != DISK_SECTORS * 512 {
        return Err(BAD);
    }
    let mut table = [[0; 64]; SLOTS];
    let mut second = table;
    let a = read_catalog(source, CATALOG[0], &mut table)?;
    let b = read_catalog(source, CATALOG[1], &mut second)?;
    if a.max(b) == 0 {
        return Err("no valid v1 catalog");
    }
    if a.min(b) == 0 {
        eprintln!("Warning: using the only intact v1 catalog");
    }
    if b > a {
        table = second;
    }
    let mut entries = Vec::new();
    for (id, e) in table.iter().enumerate() {
        if e[0] == 0 {
            continue;
        }
        let mut path = Vec::new();
        let mut parts = vec![name(e)];
        let mut parent = e[1];
        while parent != ROOT {
            let p = &table[parent as usize];
            parts.push(name(p));
            parent = p[1];
        }
        for part in parts.into_iter().rev() {
            path.push(b'/');
            path.extend_from_slice(part);
        }
        let contents = if e[0] == DIR {
            None
        } else {
            let mut data = vec![0; length(e)];
            for (i, chunk) in data.chunks_mut(512).enumerate() {
                let mut sector = [0; 512];
                source.read(data_lba(id as u8, e[0]) + i as u64, &mut sector)?;
                chunk.copy_from_slice(&sector[..chunk.len()]);
            }
            if crc(&data).to_le_bytes() != e[4..8] {
                return Err("invalid v1 file checksum");
            }
            Some(data)
        };
        entries.push((path, contents));
    }
    entries.sort_by_key(|(p, _)| p.len());
    for (path, data) in &entries {
        if let Some(data) = data {
            target.write(path, data)?;
        } else {
            target.mkdir(path)?;
        }
    }
    Ok(entries)
}
