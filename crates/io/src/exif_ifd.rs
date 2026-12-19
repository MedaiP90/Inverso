//! Reads the entries of an EXIF block, so the TIFF export can write them
//! into its own directories. The `tiff` crate cannot read a TIFF structure
//! without an image, and an EXIF block has none.

use tiff::tags::Type;

/// Tag of the pointer to the Exif sub-IFD.
const EXIF_POINTER: u16 = 0x8769;
/// Tags of the other sub-IFD pointers (GPS, interoperability). Their
/// targets are not copied, so the pointers are dropped too.
const OTHER_POINTERS: [u16; 2] = [0x8825, 0xA005];

/// Error when an EXIF block is not a valid little-endian TIFF structure.
#[derive(Debug, thiserror::Error)]
#[error("the EXIF block is damaged: {0}")]
pub struct InvalidExif(&'static str);

/// One directory entry: the tag, the field type, and the value bytes in
/// little-endian order.
#[derive(Debug)]
pub(crate) struct RawEntry {
    pub(crate) tag: u16,
    pub(crate) field_type: Type,
    pub(crate) data: Vec<u8>,
}

/// The entries of IFD0 (without sub-IFD pointers) and of the Exif sub-IFD.
#[derive(Debug, Default)]
pub(crate) struct ExifEntries {
    pub(crate) main: Vec<RawEntry>,
    pub(crate) exif: Vec<RawEntry>,
}

/// Reads IFD0 and the Exif sub-IFD of a little-endian EXIF block (it
/// starts with "II*\0"). A thumbnail IFD is ignored.
pub(crate) fn read(block: &[u8]) -> Result<ExifEntries, InvalidExif> {
    let reader = Reader(block);
    if block.get(..4) != Some(b"II*\0") {
        return Err(InvalidExif("no little-endian TIFF header"));
    }
    let mut entries = ExifEntries::default();
    for entry in reader.directory(reader.u32(4)?)? {
        match entry.tag {
            EXIF_POINTER => {
                let offset = Reader(&entry.data).u32(0)?;
                entries.exif = reader
                    .directory(offset)?
                    .into_iter()
                    .filter(|entry| !OTHER_POINTERS.contains(&entry.tag))
                    .collect();
            }
            tag if OTHER_POINTERS.contains(&tag) => {}
            _ => entries.main.push(entry),
        }
    }
    Ok(entries)
}

/// Bounds-checked little-endian reads from the block.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes(&self, offset: usize, len: usize) -> Result<&[u8], InvalidExif> {
        offset
            .checked_add(len)
            .and_then(|end| self.0.get(offset..end))
            .ok_or(InvalidExif("an offset is out of the block"))
    }

    fn u16(&self, offset: usize) -> Result<u16, InvalidExif> {
        let bytes = self.bytes(offset, 2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&self, offset: usize) -> Result<u32, InvalidExif> {
        let bytes = self.bytes(offset, 4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// The entries of the directory at `offset`.
    fn directory(&self, offset: u32) -> Result<Vec<RawEntry>, InvalidExif> {
        let offset = offset as usize;
        let count = usize::from(self.u16(offset)?);
        (0..count)
            .map(|index| self.entry(offset + 2 + 12 * index))
            .collect()
    }

    /// One 12-byte entry: tag, type, count, then the value, or its offset
    /// when it is longer than 4 bytes.
    fn entry(&self, offset: usize) -> Result<RawEntry, InvalidExif> {
        let tag = self.u16(offset)?;
        let field_type =
            Type::from_u16(self.u16(offset + 2)?).ok_or(InvalidExif("unknown field type"))?;
        let len = (self.u32(offset + 4)? as usize)
            .checked_mul(type_size(field_type))
            .ok_or(InvalidExif("a value is too long"))?;
        let value_at = if len <= 4 {
            offset + 8
        } else {
            self.u32(offset + 8)? as usize
        };
        Ok(RawEntry {
            tag,
            field_type,
            data: self.bytes(value_at, len)?.to_vec(),
        })
    }
}

/// Size in bytes of one value of a field type.
fn type_size(field_type: Type) -> usize {
    match field_type {
        Type::SHORT | Type::SSHORT => 2,
        Type::LONG | Type::SLONG | Type::FLOAT | Type::IFD => 4,
        Type::RATIONAL | Type::SRATIONAL | Type::DOUBLE | Type::LONG8 | Type::SLONG8 => 8,
        Type::IFD8 => 8,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block with IFD0 (one inline SHORT, one ASCII value at an offset,
    /// the Exif pointer) and an Exif sub-IFD with one LONG.
    fn block() -> Vec<u8> {
        let mut block = b"II*\0".to_vec();
        block.extend(8u32.to_le_bytes());
        // IFD0 at 8: 3 entries, then the next-IFD offset.
        block.extend(3u16.to_le_bytes());
        block.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0]); // Orientation = 1
        block.extend([0x0F, 0x01, 2, 0, 6, 0, 0, 0, 50, 0, 0, 0]); // Make at 50
        block.extend([0x69, 0x87, 4, 0, 1, 0, 0, 0, 56, 0, 0, 0]); // Exif IFD at 56
        block.extend(0u32.to_le_bytes());
        assert_eq!(block.len(), 50);
        block.extend(b"Leica\0");
        // Exif IFD at 56: ISO = 400.
        block.extend(1u16.to_le_bytes());
        block.extend([0x27, 0x88, 4, 0, 1, 0, 0, 0, 0x90, 0x01, 0, 0]);
        block.extend(0u32.to_le_bytes());
        block
    }

    #[test]
    fn entries_of_ifd0_and_the_exif_ifd_are_read() {
        let entries = read(&block()).unwrap();
        let main: Vec<_> = entries
            .main
            .iter()
            .map(|e| (e.tag, e.data.clone()))
            .collect();
        assert_eq!(
            main,
            [(0x0112, vec![1, 0]), (0x010F, b"Leica\0".to_vec())],
            "the Exif pointer is not a main entry"
        );
        assert_eq!(entries.exif.len(), 1);
        assert_eq!(entries.exif[0].tag, 0x8827);
        assert_eq!(entries.exif[0].field_type, Type::LONG);
        assert_eq!(entries.exif[0].data, 400u32.to_le_bytes());
    }

    #[test]
    fn damaged_blocks_are_refused() {
        assert!(read(b"MM\0*\0\0\0\x08").is_err(), "big endian");
        let mut block = block();
        block.truncate(53);
        assert!(read(&block).is_err(), "value out of the block");
        let mut block = self::block();
        block[30] = 0xFF; // a huge offset for the Make value
        assert!(read(&block).is_err());
    }
}
