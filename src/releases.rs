//! The pinned releases, and fetching them. Every file is checked against the
//! SHA-256 compiled in here, on download and again on every start.

use eyre::{Context, OptionExt, bail};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub struct Release {
    pub name: &'static str,
    pub version: &'static str,
    base_url: &'static str,
    assets: &'static [Asset],
}

struct Asset {
    /// `std::env::consts::{OS, ARCH}`
    platform: (&'static str, &'static str),
    file: &'static str,
    sha256: &'static str,
}

/// The default ethlambda build, which has ethrex inside.
pub const ETHLAMBDA: Release = Release {
    name: "ethlambda",
    version: "v2.0.1",
    base_url: "https://github.com/lambdaclass/ethlambda/releases/download",
    assets: &[
        Asset {
            platform: ("linux", "x86_64"),
            file: "ethlambda-linux-x86_64",
            sha256: "e20e353fa6473382bd04c43b41b772a5169c20928b6b134156862c34ebed3e02",
        },
        Asset {
            platform: ("linux", "aarch64"),
            file: "ethlambda-linux-aarch64",
            sha256: "4d1761d59f3b758c15715fc7cd5a8ca1dc0371917ef6aa68fffd9c89e370855d",
        },
        Asset {
            platform: ("macos", "aarch64"),
            file: "ethlambda-macos-aarch64",
            sha256: "8a6a9bdc242539ea038f0d9198d61fd6ac3892e172b3d65382fd6b66268d555a",
        },
    ],
};

pub const COMMIT_BOOST: Release = Release {
    name: "commit-boost",
    version: "v0.11.1",
    base_url: "https://github.com/Commit-Boost/commit-boost-client/releases/download",
    assets: &[
        Asset {
            platform: ("linux", "x86_64"),
            file: "commit-boost-v0.11.1-linux_x86-64.tar.gz",
            sha256: "2d73b2bfd2edd631ca71dac1d2c8e1c2ad40a30ccdd1c93e4e3c8a4a8008d524",
        },
        Asset {
            platform: ("linux", "aarch64"),
            file: "commit-boost-v0.11.1-linux_arm64.tar.gz",
            sha256: "e5fc53009d669e94786dd881998f1c717f37549179f1b664ff3a67636537ab93",
        },
        Asset {
            platform: ("macos", "aarch64"),
            file: "commit-boost-v0.11.1-darwin_arm64.tar.gz",
            sha256: "71cc680c15280f7adfcbf17356cfb4b8cfd5090d661a58c368446deb91d772cd",
        },
    ],
};

impl Release {
    /// Where the runnable binary lives once installed.
    pub fn binary(&self, bin_dir: &Path) -> PathBuf {
        bin_dir.join(format!("{}-{}", self.name, self.version))
    }

    pub fn install(&self, bin_dir: &Path) -> eyre::Result<()> {
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        let asset = self
            .assets
            .iter()
            .find(|asset| asset.platform == (os, arch))
            .ok_or_else(|| eyre::eyre!("{} has no release for {os}/{arch}", self.name))?;
        fs::create_dir_all(bin_dir)?;
        let file = bin_dir.join(format!("{}.{}", asset.file, self.version));

        if !(file.exists() && sha256(File::open(&file)?)? == asset.sha256) {
            let url = format!("{}/{}/{}", self.base_url, self.version, asset.file);
            eprintln!("downloading {url}");
            let response = ureq::get(&url)
                .call()
                .wrap_err_with(|| format!("downloading {url}"))?;
            write_verified(response.into_body().into_reader(), &file, asset.sha256)?;
        }

        // Rebuilt from the verified file every time, so a changed binary never runs.
        let mut verified = File::open(&file)?;
        if asset.file.ends_with(".tar.gz") {
            let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(verified));
            let mut entry = archive
                .entries()?
                .filter_map(Result::ok)
                .find(|entry| entry.path().is_ok_and(|path| path.ends_with(self.name)))
                .ok_or_eyre("the archive does not hold the binary")?;
            write_executable(&mut entry, &self.binary(bin_dir))
        } else {
            write_executable(&mut verified, &self.binary(bin_dir))
        }
    }
}

fn sha256(mut reader: impl Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut reader, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

/// Writes to a temporary name and renames only once the hash matches.
fn write_verified(mut reader: impl Read, path: &Path, expected: &str) -> eyre::Result<()> {
    let partial = path.with_extension("partial");
    let mut file = File::create(&partial)?;
    io::copy(&mut reader, &mut file)?;
    file.sync_all()?;
    let actual = sha256(File::open(&partial)?)?;
    if actual != expected {
        fs::remove_file(&partial)?;
        bail!(
            "{} has SHA-256 {actual}, expected {expected}",
            path.display()
        );
    }
    fs::rename(&partial, path)?;
    Ok(())
}

fn write_executable(reader: &mut impl Read, path: &Path) -> eyre::Result<()> {
    let partial = path.with_extension("partial");
    let mut file = File::create(&partial)?;
    io::copy(reader, &mut file)?;
    file.flush()?;
    fs::set_permissions(&partial, fs::Permissions::from_mode(0o755))?;
    fs::rename(&partial, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_with_the_wrong_hash_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("binary");
        let hello = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

        assert!(write_verified(&b"tampered"[..], &path, hello).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        write_verified(&b"hello"[..], &path, hello).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"hello");
    }
}
