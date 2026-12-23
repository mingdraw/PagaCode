//! Only the executable inside the exact release directory is copied. No archive path is ever
//! passed to the filesystem, including the bundled Windows SSH installer.
use crate::protocol::Result;
use flate2::read::GzDecoder;
use std::io::{self, Read, Seek, Write};

const MAX_PROGRAM: u64 = 256 << 20;
const INVALID: &str = "invalid or incomplete PagaCode release archive";

pub(super) fn extract(
    input: impl Read + Seek,
    output: &mut impl Write,
    archive_name: &str,
) -> Result<()> {
    if let Some(base) = archive_name.strip_suffix(".zip") {
        let expected = format!("{base}/pagacode.exe");
        let mut zip = zip::ZipArchive::new(input).map_err(|_| INVALID)?;
        if zip.has_duplicate_names() {
            return Err(INVALID);
        }
        let mut entry = zip.by_name(&expected).map_err(|_| INVALID)?;
        if entry.name_raw() != expected.as_bytes() || !entry.is_file() {
            return Err(INVALID);
        }
        let size = entry.size();
        return copy(&mut entry, output, size);
    }

    let base = archive_name.strip_suffix(".tar.gz").ok_or(INVALID)?;
    let expected = format!("{base}/pagacode");
    let data = GzDecoder::new(input).take(2 * MAX_PROGRAM);
    let mut archive = tar::Archive::new(data);
    let mut found = false;
    for entry in archive.entries().map_err(|_| INVALID)?.raw(true) {
        let mut entry = entry.map_err(|_| INVALID)?;
        if entry.path_bytes() != expected.as_bytes() {
            continue;
        }
        if found || !entry.header().entry_type().is_file() {
            return Err(INVALID);
        }
        let size = entry.size();
        copy(&mut entry, output, size)?;
        found = true;
    }
    let mut rest = archive.into_inner();
    io::copy(&mut rest, &mut io::sink()).map_err(|_| INVALID)?;
    if !found || rest.limit() == 0 {
        return Err(INVALID);
    }
    Ok(())
}

fn copy(reader: impl Read, output: &mut impl Write, size: u64) -> Result<()> {
    if !(1..=MAX_PROGRAM).contains(&size) {
        return Err(INVALID);
    }
    let actual = io::copy(&mut reader.take(size + 1), output).map_err(|_| INVALID)?;
    if actual != size {
        return Err(INVALID);
    }
    Ok(())
}
