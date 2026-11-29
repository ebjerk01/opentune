//! Build [`Keys`] from the caller's own key files on disk.
//!
//! `opentune-container` ships no key material of its own. To open an encrypted
//! VAG flash container you supply the firmware-specific values yourself: the FRF
//! rolling-XOR key, the 256-byte DSG substitution table, and/or an AES-128-CBC
//! key and IV. This module is a small convenience that reads those values from
//! paths **you** give it and assembles a [`Keys`].
//!
//! It deliberately has **no** default, built-in or search paths (nothing points
//! at any tool's install directory or file names), bundles no key material, and
//! never puts key bytes in an error or log — only the path and the byte lengths
//! appear. Size checks are strict: the DSG table must be 256 bytes and an AES
//! key and IV must each be 16; a wrong size is refused.

use crate::container::{crypto::BlockCipher, Error, Keys, Result, SgoCipher};
use std::path::PathBuf;

/// Required length of an AES-128 key and of its CBC IV, in bytes.
const AES_LEN: usize = 16;
/// Required length of the DSG substitution / SGO format-1 table, in bytes.
const TABLE_LEN: usize = 256;

/// Paths to the caller's own key files. Every field is optional; provide only
/// what a given container needs. None of this is bundled with the crate, and no
/// path is assumed — an empty [`KeyPaths`] yields keys with no cipher.
#[derive(Debug, Default, Clone)]
pub struct KeyPaths {
    /// FRF rolling-XOR key (`frf.key`), needed to open an encrypted `.frf`. Any
    /// length; passed through to the unpacker as-is.
    pub frf_key: Option<PathBuf>,
    /// 256-byte DSG substitution table (MQB DSG ODX / SGO format-1 blocks).
    pub dsg_table: Option<PathBuf>,
    /// 16-byte AES-128 key (Simos / DQ381 / DQ500 ODX blocks).
    pub aes_key: Option<PathBuf>,
    /// 16-byte AES-128-CBC IV that pairs with [`KeyPaths::aes_key`].
    pub aes_iv: Option<PathBuf>,
}

/// Read a file if a path is given, reporting the path (never any bytes) on error.
fn read_opt(path: &Option<PathBuf>) -> Result<Option<Vec<u8>>> {
    match path {
        None => Ok(None),
        Some(p) => match std::fs::read(p) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(source) => Err(Error::KeyFile {
                path: p.display().to_string(),
                source,
            }),
        },
    }
}

/// Require a byte slice to be exactly `N` long, reporting lengths (never bytes).
fn fixed<const N: usize>(what: &'static str, v: &[u8]) -> Result<[u8; N]> {
    v.try_into().map_err(|_| Error::KeyLength {
        what,
        expected: N,
        got: v.len(),
    })
}

/// Read the key files named in `paths` and assemble a [`Keys`].
///
/// The block cipher is chosen from what you supply: an AES key **and** IV select
/// [`BlockCipher::Aes128Cbc`]; otherwise a DSG table selects [`BlockCipher::Dsg`];
/// otherwise there is no block cipher. A DSG table also seeds the SGO format-1
/// table. Supplying only one of the AES key/IV pair is an error, as is a key file
/// of the wrong size.
pub fn load(paths: &KeyPaths) -> Result<Keys> {
    let frf_key = read_opt(&paths.frf_key)?;
    let aes_key = read_opt(&paths.aes_key)?;
    let aes_iv = read_opt(&paths.aes_iv)?;
    let dsg_table = read_opt(&paths.dsg_table)?;

    let block_cipher = match (&aes_key, &aes_iv) {
        (Some(k), Some(iv)) => BlockCipher::Aes128Cbc {
            key: fixed::<AES_LEN>("AES key", k)?,
            iv: fixed::<AES_LEN>("AES IV", iv)?,
        },
        (Some(_), None) => {
            return Err(Error::MissingKey(
                "AES IV (an AES key was given without its IV)",
            ))
        }
        (None, Some(_)) => {
            return Err(Error::MissingKey(
                "AES key (an AES IV was given without its key)",
            ))
        }
        (None, None) => match &dsg_table {
            Some(t) => BlockCipher::Dsg(Box::new(fixed::<TABLE_LEN>("DSG table", t)?)),
            None => BlockCipher::None,
        },
    };

    let sgo_table = match &dsg_table {
        Some(t) => Some(fixed::<TABLE_LEN>("DSG table", t)?),
        None => None,
    };

    Ok(Keys {
        frf_key,
        block_cipher,
        sgo_table,
        sgo_cipher: SgoCipher::default(),
    })
}

impl Keys {
    /// Build [`Keys`] from the caller's own key files. See [`load`].
    pub fn from_files(paths: &KeyPaths) -> Result<Self> {
        load(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A unique temp dir for one test. Key bytes written here are made up in the
    /// test; no real key material exists in the repo or its fixtures.
    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("otc_keyfiles_{}_{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn empty_paths_yield_no_cipher() {
        let k = load(&KeyPaths::default()).unwrap();
        assert!(k.frf_key.is_none());
        assert!(matches!(k.block_cipher, BlockCipher::None));
        assert!(k.sgo_table.is_none());
    }

    #[test]
    fn dsg_table_selects_dsg_and_seeds_sgo() {
        let dir = scratch("dsg");
        // A made-up 256-byte table (identity-ish), not a real key.
        let table: Vec<u8> = (0..=255u8).collect();
        let tbl = write(&dir, "dsg.bin", &table);
        let k = load(&KeyPaths {
            dsg_table: Some(tbl),
            ..Default::default()
        })
        .unwrap();
        assert!(matches!(k.block_cipher, BlockCipher::Dsg(_)));
        assert_eq!(k.sgo_table.unwrap().len(), TABLE_LEN);
    }

    #[test]
    fn aes_key_and_iv_select_aes() {
        let dir = scratch("aes");
        let key = write(&dir, "k.bin", &[0xABu8; AES_LEN]);
        let iv = write(&dir, "iv.bin", &[0x11u8; AES_LEN]);
        let k = load(&KeyPaths {
            aes_key: Some(key),
            aes_iv: Some(iv),
            ..Default::default()
        })
        .unwrap();
        assert!(matches!(k.block_cipher, BlockCipher::Aes128Cbc { .. }));
    }

    #[test]
    fn aes_takes_precedence_but_dsg_still_seeds_sgo() {
        let dir = scratch("both");
        let key = write(&dir, "k.bin", &[1u8; AES_LEN]);
        let iv = write(&dir, "iv.bin", &[2u8; AES_LEN]);
        let tbl = write(&dir, "dsg.bin", &[7u8; TABLE_LEN]);
        let k = load(&KeyPaths {
            aes_key: Some(key),
            aes_iv: Some(iv),
            dsg_table: Some(tbl),
            ..Default::default()
        })
        .unwrap();
        assert!(matches!(k.block_cipher, BlockCipher::Aes128Cbc { .. }));
        assert!(k.sgo_table.is_some());
    }

    #[test]
    fn aes_key_without_iv_is_refused() {
        let dir = scratch("noiv");
        let key = write(&dir, "k.bin", &[0u8; AES_LEN]);
        let err = load(&KeyPaths {
            aes_key: Some(key),
            ..Default::default()
        });
        assert!(matches!(err, Err(Error::MissingKey(_))));
    }

    #[test]
    fn wrong_aes_length_is_refused_with_lengths_only() {
        let dir = scratch("badaes");
        let key = write(&dir, "k.bin", &[0u8; 8]); // too short
        let iv = write(&dir, "iv.bin", &[0u8; AES_LEN]);
        let err = load(&KeyPaths {
            aes_key: Some(key),
            aes_iv: Some(iv),
            ..Default::default()
        });
        match err {
            Err(Error::KeyLength {
                what,
                expected,
                got,
            }) => {
                assert_eq!(what, "AES key");
                assert_eq!(expected, AES_LEN);
                assert_eq!(got, 8);
            }
            other => panic!("expected KeyLength, got {other:?}"),
        }
    }

    #[test]
    fn wrong_dsg_length_is_refused() {
        let dir = scratch("baddsg");
        let tbl = write(&dir, "dsg.bin", &[0u8; 200]);
        let err = load(&KeyPaths {
            dsg_table: Some(tbl),
            ..Default::default()
        });
        assert!(matches!(err, Err(Error::KeyLength { expected: 256, .. })));
    }

    #[test]
    fn missing_file_reports_path_not_bytes() {
        let dir = scratch("missing");
        let err = load(&KeyPaths {
            frf_key: Some(dir.join("does-not-exist.key")),
            ..Default::default()
        });
        match err {
            Err(Error::KeyFile { path, .. }) => assert!(path.contains("does-not-exist.key")),
            other => panic!("expected KeyFile, got {other:?}"),
        }
    }

    #[test]
    fn from_files_matches_load() {
        let dir = scratch("fromfiles");
        let frf = write(&dir, "frf.key", &[9u8; 32]);
        let k = Keys::from_files(&KeyPaths {
            frf_key: Some(frf),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(k.frf_key.unwrap().len(), 32);
    }
}
