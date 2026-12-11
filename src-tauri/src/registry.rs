//! Embedded public registries: IEEE MAC prefixes and Bluetooth SIG assigned numbers.
//! Built by `scripts/build_data.py`, inflated lazily on first use.

use crate::model::Mac;
use std::collections::HashMap;
use std::sync::OnceLock;

static OUI_BIN: &[u8] = include_bytes!("../data/oui.bin");
static BT_BIN: &[u8] = include_bytes!("../data/bt.bin");

struct OuiDb {
    vendors: Vec<String>,
    /// (key, vendor index) sorted by key, for 24, 28 and 36-bit prefixes.
    tables: [Vec<(u64, u32)>; 3],
}

struct BtDb {
    companies: HashMap<u16, String>,
    uuids: HashMap<u16, String>,
}

fn inflate(bin: &[u8]) -> Vec<u8> {
    // zlib stream produced by Python's zlib.compress.
    miniz_oxide::inflate::decompress_to_vec_zlib(bin).unwrap_or_default()
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.p..self.p + n)?;
        self.p += n;
        Some(s)
    }
    fn uint(&mut self, n: usize) -> Option<u64> {
        let s = self.take(n)?;
        Some(s.iter().rev().fold(0u64, |acc, &x| (acc << 8) | x as u64))
    }
    fn str8(&mut self) -> Option<String> {
        let n = self.uint(1)? as usize;
        Some(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

fn oui_db() -> &'static OuiDb {
    static DB: OnceLock<OuiDb> = OnceLock::new();
    DB.get_or_init(|| {
        let raw = inflate(OUI_BIN);
        let mut r = Reader { b: &raw, p: 0 };
        let mut db = OuiDb { vendors: Vec::new(), tables: [Vec::new(), Vec::new(), Vec::new()] };
        let parse = |r: &mut Reader, db: &mut OuiDb| -> Option<()> {
            if r.take(4)? != b"OUI2" {
                return None;
            }
            let n = r.uint(4)? as usize;
            db.vendors.reserve(n);
            for _ in 0..n {
                db.vendors.push(r.str8()?);
            }
            for (i, key_len) in [3usize, 4, 5].into_iter().enumerate() {
                let count = r.uint(4)? as usize;
                let t = &mut db.tables[i];
                t.reserve(count);
                for _ in 0..count {
                    let key = r.uint(key_len)?;
                    let v = r.uint(3)? as u32;
                    t.push((key, v));
                }
            }
            Some(())
        };
        if parse(&mut r, &mut db).is_none() {
            db = OuiDb { vendors: Vec::new(), tables: [Vec::new(), Vec::new(), Vec::new()] };
        }
        db
    })
}

fn bt_db() -> &'static BtDb {
    static DB: OnceLock<BtDb> = OnceLock::new();
    DB.get_or_init(|| {
        let raw = inflate(BT_BIN);
        let mut r = Reader { b: &raw, p: 0 };
        let mut db = BtDb { companies: HashMap::new(), uuids: HashMap::new() };
        let mut parse = || -> Option<()> {
            if r.take(4)? != b"BTD1" {
                return None;
            }
            for map in [&mut db.companies, &mut db.uuids] {
                let n = r.uint(2)? as usize;
                for _ in 0..n {
                    let id = r.uint(2)? as u16;
                    let name = r.str8()?;
                    map.insert(id, name);
                }
            }
            Some(())
        };
        let _ = parse();
        db
    })
}

/// Manufacturer registered for the MAC prefix, most specific block first.
pub fn mac_vendor(mac: &Mac) -> Option<&'static str> {
    if crate::model::mac_is_random(mac) {
        return None;
    }
    let db = oui_db();
    let v = mac.iter().fold(0u64, |acc, &x| (acc << 8) | x as u64);
    for (i, bits) in [(2usize, 36u32), (1, 28), (0, 24)] {
        let key = v >> (48 - bits);
        let t = &db.tables[i];
        if let Ok(pos) = t.binary_search_by_key(&key, |e| e.0) {
            return db.vendors.get(t[pos].1 as usize).map(String::as_str);
        }
    }
    None
}

/// Bluetooth SIG company name for a manufacturer-data company identifier.
pub fn bt_company(id: u16) -> Option<&'static str> {
    bt_db().companies.get(&id).map(String::as_str)
}

/// Bluetooth SIG member name for a 16-bit service UUID (0xFCxx to 0xFEFF range).
pub fn bt_member_uuid(uuid16: u16) -> Option<&'static str> {
    bt_db().uuids.get(&uuid16).map(String::as_str)
}

/// Extracts the 16-bit alias of a Bluetooth base UUID (`0000xxxx-0000-1000-8000-00805f9b34fb`).
pub fn uuid16(uuid: &str) -> Option<u16> {
    let u = uuid.to_ascii_lowercase();
    if u.len() == 36 && u.starts_with("0000") && u.ends_with("-0000-1000-8000-00805f9b34fb") {
        u16::from_str_radix(&u[4..8], 16).ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_prefixes() {
        assert_eq!(mac_vendor(&[0x00, 0xBC, 0x99, 1, 2, 3]), Some("Hangzhou Hikvision Digital Technology"));
        assert!(mac_vendor(&[0x02, 0xBC, 0x99, 1, 2, 3]).is_none(), "random MAC has no vendor");
        assert_eq!(bt_company(0x004C), Some("Apple"));
        assert_eq!(uuid16("0000feed-0000-1000-8000-00805f9b34fb"), Some(0xFEED));
    }
}
