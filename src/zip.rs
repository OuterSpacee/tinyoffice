//! Minimal ZIP reader and writer (PKWARE APPNOTE subset used by OOXML).
//!
//! Reading supports stored and deflated entries, data descriptors and ZIP64
//! sizes/offsets. Writing is deterministic: fixed timestamps, entry order as
//! given, no extra fields. Raw (still compressed) entries can be copied from
//! a reader to a writer untouched, which is how untouched OOXML parts survive
//! a round trip byte for byte.

use crate::Error;

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

/// CRC-32 (IEEE) as used by ZIP and PNG.
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

/// Continue a CRC-32 computation.
pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in data {
        c = CRC_TABLE[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

/// Raw deflate (no zlib header).
pub fn deflate(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec(data, 6)
}

/// Raw inflate (no zlib header) with an output size limit.
pub fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    miniz_oxide::inflate::decompress_to_vec_with_limit(data, limit)
        .map_err(|_| Error::new("zip: corrupt deflate stream"))
}

/// zlib-wrapped deflate (used by PNG and PDF FlateDecode).
pub fn zlib_compress(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
}

/// zlib-wrapped inflate.
pub fn zlib_decompress(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, limit)
        .map_err(|_| Error::new("corrupt zlib stream"))
}

/// Largest uncompressed entry we are willing to inflate (protects against zip bombs).
pub const MAX_ENTRY: usize = 1 << 30;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    pub crc: u32,
    pub compressed_size: u64,
    pub size: u64,
    data_offset: u64,
}

/// A parsed ZIP archive borrowing the archive bytes.
pub struct ZipReader<'a> {
    data: &'a [u8],
    pub entries: Vec<Entry>,
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    d.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}
fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn u64_at(d: &[u8], o: usize) -> Option<u64> {
    d.get(o..o + 8).map(|s| {
        let mut b = [0u8; 8];
        b.copy_from_slice(s);
        u64::from_le_bytes(b)
    })
}

fn bad() -> Error {
    Error::new("not a valid zip archive (is this an OOXML file?)")
}

impl<'a> ZipReader<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self, Error> {
        if data.len() < 22 {
            return Err(bad());
        }
        // Find end of central directory record, scanning back over a possible comment.
        let min = data.len().saturating_sub(22 + 65535);
        let mut eocd = None;
        let mut i = data.len() - 22;
        loop {
            if u32_at(data, i) == Some(0x0605_4b50) {
                eocd = Some(i);
                break;
            }
            if i == min {
                break;
            }
            i -= 1;
        }
        let eocd = eocd.ok_or_else(bad)?;
        let mut count = u16_at(data, eocd + 10).ok_or_else(bad)? as u64;
        let mut cd_size = u32_at(data, eocd + 12).ok_or_else(bad)? as u64;
        let mut cd_off = u32_at(data, eocd + 16).ok_or_else(bad)? as u64;
        // ZIP64 end of central directory locator directly precedes the EOCD.
        if eocd >= 20 && u32_at(data, eocd - 20) == Some(0x0706_4b50) {
            let z64 = u64_at(data, eocd - 12).ok_or_else(bad)? as usize;
            if u32_at(data, z64) == Some(0x0606_4b50) {
                count = u64_at(data, z64 + 32).ok_or_else(bad)?;
                cd_size = u64_at(data, z64 + 40).ok_or_else(bad)?;
                cd_off = u64_at(data, z64 + 48).ok_or_else(bad)?;
            }
        }
        if cd_off.checked_add(cd_size).map_or(true, |e| e > data.len() as u64) {
            return Err(bad());
        }
        let mut entries = Vec::with_capacity(count.min(100_000) as usize);
        let mut p = cd_off as usize;
        for _ in 0..count {
            if u32_at(data, p) != Some(0x0201_4b50) {
                return Err(bad());
            }
            let method = u16_at(data, p + 10).ok_or_else(bad)?;
            let crc = u32_at(data, p + 16).ok_or_else(bad)?;
            let mut csize = u32_at(data, p + 20).ok_or_else(bad)? as u64;
            let mut usize_ = u32_at(data, p + 24).ok_or_else(bad)? as u64;
            let name_len = u16_at(data, p + 28).ok_or_else(bad)? as usize;
            let extra_len = u16_at(data, p + 30).ok_or_else(bad)? as usize;
            let comment_len = u16_at(data, p + 32).ok_or_else(bad)? as usize;
            let mut local = u32_at(data, p + 42).ok_or_else(bad)? as u64;
            let name_bytes = data.get(p + 46..p + 46 + name_len).ok_or_else(bad)?;
            let name = String::from_utf8_lossy(name_bytes).into_owned();
            // ZIP64 extended information extra field.
            let extra = data.get(p + 46 + name_len..p + 46 + name_len + extra_len).ok_or_else(bad)?;
            let mut e = 0;
            while e + 4 <= extra.len() {
                let id = u16_at(extra, e).unwrap_or(0);
                let len = u16_at(extra, e + 2).unwrap_or(0) as usize;
                if id == 1 {
                    let mut q = e + 4;
                    if usize_ == 0xFFFF_FFFF {
                        usize_ = u64_at(extra, q).ok_or_else(bad)?;
                        q += 8;
                    }
                    if csize == 0xFFFF_FFFF {
                        csize = u64_at(extra, q).ok_or_else(bad)?;
                        q += 8;
                    }
                    if local == 0xFFFF_FFFF {
                        local = u64_at(extra, q).ok_or_else(bad)?;
                    }
                }
                e += 4 + len;
            }
            let lp = local as usize;
            if u32_at(data, lp) != Some(0x0403_4b50) {
                return Err(bad());
            }
            let lname = u16_at(data, lp + 26).ok_or_else(bad)? as usize;
            let lextra = u16_at(data, lp + 28).ok_or_else(bad)? as usize;
            let data_offset = (lp + 30 + lname + lextra) as u64;
            if data_offset.checked_add(csize).map_or(true, |e| e > data.len() as u64) {
                return Err(bad());
            }
            if !name.ends_with('/') {
                entries.push(Entry { name, method, crc, compressed_size: csize, size: usize_, data_offset });
            }
            p += 46 + name_len + extra_len + comment_len;
        }
        Ok(ZipReader { data, entries })
    }

    pub fn find(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
            .or_else(|| self.entries.iter().find(|e| e.name.eq_ignore_ascii_case(name)))
    }

    /// The raw (possibly compressed) bytes of an entry.
    pub fn raw(&self, e: &Entry) -> &'a [u8] {
        &self.data[e.data_offset as usize..(e.data_offset + e.compressed_size) as usize]
    }

    /// Decompressed entry contents, CRC checked.
    pub fn read(&self, e: &Entry) -> Result<Vec<u8>, Error> {
        let raw = self.raw(e);
        let out = match e.method {
            0 => raw.to_vec(),
            8 => {
                let limit = (e.size as usize).clamp(1, MAX_ENTRY);
                inflate(raw, limit)?
            }
            m => return Err(Error::new(format!("zip: unsupported compression method {m} for {}", e.name))),
        };
        if crc32(&out) != e.crc {
            return Err(Error::new(format!("zip: CRC mismatch in {}", e.name)));
        }
        Ok(out)
    }
}

/// Deterministic ZIP writer.
#[derive(Default)]
pub struct ZipWriter {
    out: Vec<u8>,
    central: Vec<u8>,
    count: u64,
}

// 1980-01-01 00:00:00 in DOS format: fixed so output is reproducible.
const DOS_TIME: u16 = 0;
const DOS_DATE: u16 = (1 << 5) | 1;

impl ZipWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add an entry, deflating it when that makes it smaller.
    pub fn add(&mut self, name: &str, data: &[u8]) {
        let crc = crc32(data);
        let comp = deflate(data);
        if comp.len() < data.len() {
            self.add_raw(name, 8, crc, data.len() as u64, &comp);
        } else {
            self.add_raw(name, 0, crc, data.len() as u64, data);
        }
    }

    /// Add an entry stored without compression (e.g. already-compressed media).
    pub fn add_stored(&mut self, name: &str, data: &[u8]) {
        self.add_raw(name, 0, crc32(data), data.len() as u64, data);
    }

    /// Add pre-compressed bytes verbatim (used to copy untouched parts).
    pub fn add_raw(&mut self, name: &str, method: u16, crc: u32, size: u64, raw: &[u8]) {
        let offset = self.out.len() as u64;
        let zip64 = size >= 0xFFFF_FFFF || raw.len() as u64 >= 0xFFFF_FFFF || offset >= 0xFFFF_FFFF;
        let name_b = name.as_bytes();
        let version: u16 = if zip64 { 45 } else { 20 };
        // Local header.
        let mut extra_local = Vec::new();
        if zip64 {
            extra_local.extend_from_slice(&1u16.to_le_bytes());
            extra_local.extend_from_slice(&16u16.to_le_bytes());
            extra_local.extend_from_slice(&size.to_le_bytes());
            extra_local.extend_from_slice(&(raw.len() as u64).to_le_bytes());
        }
        let o = &mut self.out;
        o.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        o.extend_from_slice(&version.to_le_bytes());
        o.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 names
        o.extend_from_slice(&method.to_le_bytes());
        o.extend_from_slice(&DOS_TIME.to_le_bytes());
        o.extend_from_slice(&DOS_DATE.to_le_bytes());
        o.extend_from_slice(&crc.to_le_bytes());
        let (cs, us) = if zip64 { (0xFFFF_FFFFu32, 0xFFFF_FFFFu32) } else { (raw.len() as u32, size as u32) };
        o.extend_from_slice(&cs.to_le_bytes());
        o.extend_from_slice(&us.to_le_bytes());
        o.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        o.extend_from_slice(&(extra_local.len() as u16).to_le_bytes());
        o.extend_from_slice(name_b);
        o.extend_from_slice(&extra_local);
        o.extend_from_slice(raw);
        // Central directory record.
        let mut extra_c = Vec::new();
        if zip64 {
            extra_c.extend_from_slice(&1u16.to_le_bytes());
            extra_c.extend_from_slice(&24u16.to_le_bytes());
            extra_c.extend_from_slice(&size.to_le_bytes());
            extra_c.extend_from_slice(&(raw.len() as u64).to_le_bytes());
            extra_c.extend_from_slice(&offset.to_le_bytes());
        }
        let c = &mut self.central;
        c.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        c.extend_from_slice(&version.to_le_bytes()); // made by
        c.extend_from_slice(&version.to_le_bytes()); // needed
        c.extend_from_slice(&0x0800u16.to_le_bytes());
        c.extend_from_slice(&method.to_le_bytes());
        c.extend_from_slice(&DOS_TIME.to_le_bytes());
        c.extend_from_slice(&DOS_DATE.to_le_bytes());
        c.extend_from_slice(&crc.to_le_bytes());
        c.extend_from_slice(&cs.to_le_bytes());
        c.extend_from_slice(&us.to_le_bytes());
        c.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        c.extend_from_slice(&(extra_c.len() as u16).to_le_bytes());
        c.extend_from_slice(&0u16.to_le_bytes()); // comment
        c.extend_from_slice(&0u16.to_le_bytes()); // disk
        c.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        c.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        let lo = if zip64 { 0xFFFF_FFFFu32 } else { offset as u32 };
        c.extend_from_slice(&lo.to_le_bytes());
        c.extend_from_slice(name_b);
        c.extend_from_slice(&extra_c);
        self.count += 1;
    }

    pub fn finish(mut self) -> Vec<u8> {
        let cd_off = self.out.len() as u64;
        let cd_size = self.central.len() as u64;
        self.out.extend_from_slice(&self.central);
        let need64 = self.count >= 0xFFFF || cd_off >= 0xFFFF_FFFF || cd_size >= 0xFFFF_FFFF;
        if need64 {
            let z64 = self.out.len() as u64;
            let o = &mut self.out;
            o.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
            o.extend_from_slice(&44u64.to_le_bytes());
            o.extend_from_slice(&45u16.to_le_bytes());
            o.extend_from_slice(&45u16.to_le_bytes());
            o.extend_from_slice(&0u32.to_le_bytes());
            o.extend_from_slice(&0u32.to_le_bytes());
            o.extend_from_slice(&self.count.to_le_bytes());
            o.extend_from_slice(&self.count.to_le_bytes());
            o.extend_from_slice(&cd_size.to_le_bytes());
            o.extend_from_slice(&cd_off.to_le_bytes());
            o.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
            o.extend_from_slice(&0u32.to_le_bytes());
            o.extend_from_slice(&z64.to_le_bytes());
            o.extend_from_slice(&1u32.to_le_bytes());
        }
        let o = &mut self.out;
        o.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        o.extend_from_slice(&0u16.to_le_bytes());
        o.extend_from_slice(&0u16.to_le_bytes());
        let n = self.count.min(0xFFFF) as u16;
        o.extend_from_slice(&n.to_le_bytes());
        o.extend_from_slice(&n.to_le_bytes());
        o.extend_from_slice(&(cd_size.min(0xFFFF_FFFF) as u32).to_le_bytes());
        o.extend_from_slice(&(cd_off.min(0xFFFF_FFFF) as u32).to_le_bytes());
        o.extend_from_slice(&0u16.to_le_bytes());
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_known() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn roundtrip() {
        let mut w = ZipWriter::new();
        let big = "hello world ".repeat(1000);
        w.add("a.txt", big.as_bytes());
        w.add("dir/b.bin", &[0, 1, 2, 3]);
        w.add_stored("c.png", b"\x89PNG");
        let bytes = w.finish();
        let r = ZipReader::new(&bytes).unwrap();
        assert_eq!(r.entries.len(), 3);
        assert_eq!(r.read(r.find("a.txt").unwrap()).unwrap(), big.as_bytes());
        assert_eq!(r.read(r.find("dir/b.bin").unwrap()).unwrap(), vec![0, 1, 2, 3]);
        assert_eq!(r.find("a.txt").unwrap().method, 8);
        assert_eq!(r.find("dir/b.bin").unwrap().method, 0);
    }

    #[test]
    fn deterministic() {
        let mk = || {
            let mut w = ZipWriter::new();
            w.add("x", b"abc");
            w.finish()
        };
        assert_eq!(mk(), mk());
    }

    #[test]
    fn rejects_garbage() {
        assert!(ZipReader::new(b"not a zip at all, definitely not").is_err());
        assert!(ZipReader::new(b"").is_err());
    }

    #[test]
    fn detects_crc_corruption() {
        let mut w = ZipWriter::new();
        w.add_stored("a", b"abcdef");
        let mut bytes = w.finish();
        let pos = bytes.windows(6).position(|w| w == b"abcdef").unwrap();
        bytes[pos] = b'X';
        let r = ZipReader::new(&bytes).unwrap();
        assert!(r.read(&r.entries[0]).is_err());
    }
}
