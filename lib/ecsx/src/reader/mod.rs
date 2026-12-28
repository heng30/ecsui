mod container_layout;
mod entry;
mod finding;
mod flat_layout;
#[cfg(test)]
mod length;
mod limits;
mod options;
mod preflight;
mod primary;
#[cfg(test)]
mod ranges;

pub use crate::error::ReadError;
pub use crate::media::integrity::{
    IntegrityError, IntegrityRange, IntegrityScan, MediaIntegrityScan, RangeCheck,
};
pub use crate::media::{
    MediaFlags, MediaHeader, MediaLayout, MediaPayloadError, MediaSectionDescriptor,
    MediaSectionFlags, MediaSectionKind, MetadataScan, SectionScan, WholeDataScan,
};
pub use container_layout::{ChunkLocation, ContainerLayout};
pub use entry::{ChunkRef, EntryIter};
pub use finding::{ComplianceFinding, FindingIter};
pub use flat_layout::FlatImageLayout;
pub use limits::PayloadLimits;
pub use options::{ReadOptions, TrailingBytesPolicy};
pub use preflight::{PayloadLocation, PayloadValidationError, PayloadValidationFailure};
pub(crate) use preflight::{PreflightStatus, preflight_chunk, require_understood_critical};

use crate::ImageView;
use crate::crc32;
use crate::header::{
    CHUNK_FILE_HEADER_LEN, ChunkFileHeader, FILE_HEADER_LEN, FLAT_HEADER_LEN, FileHeader,
    FlatHeader, Layout, MAGIC, VERSION_MAJOR, VERSION_MINOR,
};
use crate::wire::{read_u16_le, read_u32_le, slice};
use entry::ChunkTableMeta;

/// 已解析但未分配负载的 MIRX 容器头部。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContainerHeader {
    Flat(FlatHeader),
    Chunk(ChunkFileHeader),
}

impl ContainerHeader {
    /// 返回头部声明的 primary 分块类型；FLAT 容器没有该类型并返回 `None`。
    pub(crate) fn primary_type(self) -> Option<crate::ChunkType> {
        match self {
            Self::Flat(_) => None,
            Self::Chunk(header) => crate::ChunkType::new(header.primary_chunk_type),
        }
    }
    /// 返回两种布局共有的文件头部。
    pub(crate) const fn file(self) -> FileHeader {
        match self {
            Self::Flat(header) => header.file,
            Self::Chunk(header) => header.file,
        }
    }
}

/// 针对单个 MIRX 源缓冲区的零分配结构视图。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reader<'a> {
    bytes: &'a [u8],
    logical_len: usize,
    header: ContainerHeader,
    flat_image: Option<ImageView<'a>>,
    chunk_table: Option<ChunkTableMeta>,
}

impl<'a> Reader<'a> {
    /// 校验容器结构与关键负载语义，且不进行分配。
    ///
    /// # 参数
    /// - `bytes`: MIRX 源缓冲区
    ///
    /// # 返回值
    /// 校验通过的读取器。
    ///
    /// # 错误
    /// 结构非法、关键负载校验失败或存在被拒绝的尾随字节时返回对应错误。
    pub fn open(bytes: &'a [u8]) -> Result<Self, ReadError> {
        Self::open_with(bytes, &ReadOptions::default())
    }

    /// 按指定选项打开并校验 MIRX 源缓冲区。
    ///
    /// # 参数
    /// - `bytes`: MIRX 源缓冲区
    /// - `options`: 结构限制、负载上限与尾随字节策略
    ///
    /// # 返回值
    /// 校验通过的读取器。
    ///
    /// # 错误
    /// 结构非法、关键负载校验失败或存在被拒绝的尾随字节时返回对应错误。
    pub fn open_with(bytes: &'a [u8], options: &ReadOptions) -> Result<Self, ReadError> {
        let reader = Self::open_structural_with(bytes, options)?;
        reader.validate_critical_payloads(&options.payload_limits())?;
        Ok(reader)
    }

    /// 打开结构合法的源缓冲区，但不应用关键负载策略。
    ///
    /// 文档打开流程使用这一入口来应用显式的按类型能力授权；公开的 Reader 入口仍保持严格校验。
    pub(crate) fn open_structural_with(
        bytes: &'a [u8],
        options: &ReadOptions,
    ) -> Result<Self, ReadError> {
        Self::open_structural_impl(bytes, options)
    }

    /// 执行不涉及负载校验的结构打开流程。
    ///
    /// # 参数
    /// - `bytes`: MIRX 源缓冲区
    /// - `options`: 结构限制与尾随字节策略
    ///
    /// # 返回值
    /// 结构校验通过的读取器。
    ///
    /// # 错误
    /// 头部、分块表、分块记录非法或存在被拒绝的尾随字节时返回对应错误。
    fn open_structural_impl(bytes: &'a [u8], options: &ReadOptions) -> Result<Self, ReadError> {
        let (layout, flat) = ContainerLayout::inspect(bytes, Some(bytes.len()), options)?;
        let header = layout.header;
        let logical_len = layout.logical_len();
        let flat_image = flat.map(|flat| ImageView::from_flat_layout(bytes, flat));
        let chunk_table = layout.table;
        if let Some(table) = chunk_table {
            table.validate_records(&bytes[..logical_len], logical_len)?;
        }

        if logical_len < bytes.len()
            && options.trailing_bytes_policy() == TrailingBytesPolicy::Reject
        {
            return Err(ReadError::TrailingBytes {
                logical_len,
                actual_len: bytes.len(),
            });
        }

        Ok(Self {
            bytes,
            logical_len,
            header,
            flat_image,
            chunk_table,
        })
    }

    /// 返回已解析的容器头部，供测试检查布局分支。
    #[cfg(test)]
    const fn header(&self) -> ContainerHeader {
        self.header
    }

    /// 返回两种布局共有的文件头部。
    pub(crate) const fn file_header(&self) -> FileHeader {
        self.header.file()
    }

    /// 返回容器的布局类型（FLAT 或 CHUNK）。
    pub const fn layout(&self) -> Layout {
        self.file_header().layout
    }

    /// 返回完整的原始源缓冲区，包含可能存在的尾随字节。
    pub const fn source(&self) -> &'a [u8] {
        self.bytes
    }

    /// 返回 MIRX 逻辑文件边界长度。
    pub const fn logical_len(&self) -> usize {
        self.logical_len
    }

    /// 返回逻辑文件边界内的源缓冲区切片。
    pub fn logical_source(&self) -> &'a [u8] {
        &self.bytes[..self.logical_len]
    }

    /// 返回逻辑文件边界之后的尾随字节。
    pub fn trailing_bytes(&self) -> &'a [u8] {
        &self.bytes[self.logical_len..]
    }

    /// 返回源缓冲区是否在逻辑文件边界之后还有尾随字节。
    pub const fn has_trailing_bytes(&self) -> bool {
        self.logical_len < self.bytes.len()
    }

    /// 返回已校验的 FLAT 图像视图。
    pub const fn flat_image(&self) -> Option<ImageView<'a>> {
        self.flat_image
    }

    /// 返回逻辑文件边界内分块表条目的迭代器。
    pub fn chunks(&self) -> EntryIter<'a> {
        let bytes = self.logical_source();
        match self.chunk_table {
            Some(table) => EntryIter::new(bytes, table),
            None => EntryIter::empty(bytes),
        }
    }
}

/// 校验分块文件声明大小并计算逻辑长度。
///
/// # 参数
/// - `header`: 分块文件头部
/// - `available`: 实际可用的字节数
///
/// # 返回值
/// 通过校验的声明逻辑长度。
///
/// # 错误
/// 声明大小小于头部长度时返回 `InvalidFileSize`，溢出时返回 `SizeOverflow`，可用字节不足时返回 `Truncated`。
fn chunk_logical_len(header: ChunkFileHeader, available: usize) -> Result<usize, ReadError> {
    if header.file_size < CHUNK_FILE_HEADER_LEN as u32 {
        return Err(ReadError::InvalidFileSize {
            declared: header.file_size,
            minimum: CHUNK_FILE_HEADER_LEN as u32,
        });
    }
    let logical_len = usize::try_from(header.file_size).map_err(|_| ReadError::SizeOverflow)?;
    if available < logical_len {
        return Err(ReadError::Truncated {
            needed: logical_len,
            available,
        });
    }
    Ok(logical_len)
}

/// 解析并校验两种布局共有的文件头部。
///
/// # 参数
/// - `bytes`: 源缓冲区
///
/// # 返回值
/// 解析通过的文件头部。
///
/// # 错误
/// 长度不足、魔数不符、版本不受支持、保留位非零或布局未知时返回对应错误。
fn parse_file_header(bytes: &[u8]) -> Result<FileHeader, ReadError> {
    require_len(bytes, FILE_HEADER_LEN)?;
    if bytes[..MAGIC.len()] != MAGIC {
        return Err(ReadError::BadMagic);
    }

    let version_major = bytes[4];
    let version_minor = bytes[5];
    if version_major != VERSION_MAJOR || version_minor != VERSION_MINOR {
        return Err(ReadError::UnsupportedVersion {
            major: version_major,
            minor: version_minor,
        });
    }
    if bytes[7] != 0 {
        return Err(ReadError::ReservedNonZero { offset: 7 });
    }

    let layout = Layout::from_u8(bytes[6]).ok_or(ReadError::UnknownLayout(bytes[6]))?;
    Ok(FileHeader {
        version_major,
        version_minor,
        layout,
        flags: bytes[7],
    })
}

/// 解析并校验 FLAT 布局专属头部。
///
/// # 参数
/// - `bytes`: 源缓冲区
/// - `file`: 已解析的共有文件头部
///
/// # 返回值
/// 解析通过的 FLAT 头部。
///
/// # 错误
/// 长度不足、保留字节非零、头部 CRC 不匹配或读取字段越界时返回对应错误。
fn parse_flat_header(bytes: &[u8], file: FileHeader) -> Result<FlatHeader, ReadError> {
    require_len(bytes, FLAT_HEADER_LEN)?;
    require_zero(bytes, &[9, 10, 11])?;
    validate_crc(bytes, 24, 24)?;

    Ok(FlatHeader {
        file,
        color_format: bytes[8],
        width: read_u32(bytes, 12)?,
        height: read_u32(bytes, 16)?,
        stride: read_u32(bytes, 20)?,
        header_crc32: read_u32(bytes, 24)?,
    })
}

/// 解析并校验分块布局专属头部。
///
/// # 参数
/// - `bytes`: 源缓冲区
/// - `file`: 已解析的共有文件头部
///
/// # 返回值
/// 解析通过的分块文件头部。
///
/// # 错误
/// 长度不足、保留字节非零、头部 CRC 不匹配或读取字段越界时返回对应错误。
fn parse_chunk_header(bytes: &[u8], file: FileHeader) -> Result<ChunkFileHeader, ReadError> {
    require_len(bytes, CHUNK_FILE_HEADER_LEN)?;
    require_zero(bytes, &[10, 11, 36, 37, 38, 39])?;
    validate_crc(bytes, 40, 40)?;

    Ok(ChunkFileHeader {
        file,
        chunk_count: read_u16(bytes, 8)?,
        chunk_table_offset: read_u32(bytes, 12)?,
        file_size: read_u32(bytes, 16)?,
        primary_chunk_type: read_u16(bytes, 20)?,
        primary_sample_layout: read_u16(bytes, 22)?,
        primary_width: read_u32(bytes, 24)?,
        primary_height: read_u32(bytes, 28)?,
        primary_stride: read_u32(bytes, 32)?,
        header_crc32: read_u32(bytes, 40)?,
    })
}

/// 要求源缓冲区至少有指定字节数。
///
/// # 错误
/// 可用字节不足时返回 `Truncated`。
fn require_len(bytes: &[u8], needed: usize) -> Result<(), ReadError> {
    if bytes.len() < needed {
        return Err(ReadError::Truncated {
            needed,
            available: bytes.len(),
        });
    }
    Ok(())
}

/// 要求指定偏移处的字节均为零。
///
/// # 错误
/// 任一偏移处非零时返回 `ReservedNonZero`。
fn require_zero(bytes: &[u8], offsets: &[usize]) -> Result<(), ReadError> {
    for &offset in offsets {
        if bytes[offset] != 0 {
            return Err(ReadError::ReservedNonZero { offset });
        }
    }
    Ok(())
}

/// 校验指定头部区段的 CRC32 是否与存储值一致。
///
/// # 参数
/// - `bytes`: 源缓冲区
/// - `covered_len`: 参与校验的字节数
/// - `stored_offset`: 存储 CRC32 的偏移
///
/// # 错误
/// 区段或存储字段越界时返回 `Truncated`，校验值不一致时返回 `HeaderCrcMismatch`。
fn validate_crc(bytes: &[u8], covered_len: usize, stored_offset: usize) -> Result<(), ReadError> {
    let covered = slice(bytes, 0, covered_len).ok_or(ReadError::Truncated {
        needed: covered_len,
        available: bytes.len(),
    })?;
    let expected = read_u32(bytes, stored_offset)?;
    let actual = crc32(covered);
    if expected != actual {
        return Err(ReadError::HeaderCrcMismatch { expected, actual });
    }
    Ok(())
}

/// 从指定偏移读取小端 `u16` 字段。
///
/// # 错误
/// 字节不足时返回 `Truncated`。
fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, ReadError> {
    read_u16_le(bytes, offset).ok_or(ReadError::Truncated {
        needed: offset.saturating_add(2),
        available: bytes.len(),
    })
}

/// 从指定偏移读取小端 `u32` 字段。
///
/// # 错误
/// 字节不足时返回 `Truncated`。
fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, ReadError> {
    read_u32_le(bytes, offset).ok_or(ReadError::Truncated {
        needed: offset.saturating_add(4),
        available: bytes.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 构造带有效 CRC 的 RGB565 FLAT 头部（2x1，步长 4）。
    fn flat_header(minor: u8, flags: u8) -> [u8; FLAT_HEADER_LEN] {
        let mut bytes = [0; FLAT_HEADER_LEN];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4] = VERSION_MAJOR;
        bytes[5] = minor;
        bytes[6] = Layout::Flat.to_u8();
        bytes[7] = flags;
        bytes[8] = crate::ColorFormat::RGB565.to_u8();
        bytes[12..16].copy_from_slice(&2u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&4u32.to_le_bytes());
        let checksum = crc32(&bytes[..24]);
        bytes[24..28].copy_from_slice(&checksum.to_le_bytes());
        bytes
    }

    /// 构造在头部之后附加 4 字节平面数据的 FLAT 文件缓冲区。
    fn flat_file(minor: u8, flags: u8) -> alloc::vec::Vec<u8> {
        let mut bytes = alloc::vec::Vec::from(flat_header(minor, flags));
        bytes.extend_from_slice(&[0; 4]);
        bytes
    }

    /// 构造带有效 CRC、分块数为零且文件大小为 44 的分块头部。
    fn chunk_header(minor: u8, flags: u8) -> [u8; CHUNK_FILE_HEADER_LEN] {
        let mut bytes = [0; CHUNK_FILE_HEADER_LEN];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4] = VERSION_MAJOR;
        bytes[5] = minor;
        bytes[6] = Layout::Chunk.to_u8();
        bytes[7] = flags;
        bytes[8..10].copy_from_slice(&0u16.to_le_bytes());
        bytes[12..16].copy_from_slice(&44u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&44u32.to_le_bytes());
        let checksum = crc32(&bytes[..40]);
        bytes[40..44].copy_from_slice(&checksum.to_le_bytes());
        bytes
    }

    /// 验证能零分配打开 FLAT 与分块头部并保持源缓冲区借用关系。
    #[test]
    fn opens_flat_and_chunk_headers_without_allocation() {
        let flat = flat_file(VERSION_MINOR, 0);
        let reader = Reader::open(&flat).unwrap();
        assert_eq!(reader.layout(), Layout::Flat);
        assert_eq!(reader.source().as_ptr(), flat.as_ptr());
        assert!(matches!(reader.header(), ContainerHeader::Flat(_)));

        let chunk = chunk_header(VERSION_MINOR, 0);
        let reader = Reader::open(&chunk).unwrap();
        assert_eq!(reader.layout(), Layout::Chunk);
        assert!(matches!(reader.header(), ContainerHeader::Chunk(_)));
    }

    /// 验证截断、错误魔数、不支持的版本与未知布局会被拒绝。
    #[test]
    fn rejects_common_header_failures() {
        assert_eq!(
            Reader::open(&MAGIC),
            Err(ReadError::Truncated {
                needed: FILE_HEADER_LEN,
                available: MAGIC.len(),
            })
        );

        let mut bad_magic = flat_header(VERSION_MINOR, 0);
        bad_magic[0] = b'X';
        assert_eq!(Reader::open(&bad_magic), Err(ReadError::BadMagic));

        let mut bad_version = flat_header(VERSION_MINOR, 0);
        bad_version[4] = VERSION_MAJOR + 1;
        assert!(matches!(
            Reader::open(&bad_version),
            Err(ReadError::UnsupportedVersion { .. })
        ));

        let mut bad_layout = flat_header(VERSION_MINOR, 0);
        bad_layout[6] = 0xff;
        assert_eq!(
            Reader::open(&bad_layout),
            Err(ReadError::UnknownLayout(0xff))
        );
    }

    /// 验证布局专属头部截断与头部 CRC 不匹配会被拒绝。
    #[test]
    fn rejects_layout_header_truncation_and_crc_mismatch() {
        let flat = flat_header(VERSION_MINOR, 0);
        assert_eq!(
            Reader::open(&flat[..FLAT_HEADER_LEN - 1]),
            Err(ReadError::Truncated {
                needed: FLAT_HEADER_LEN,
                available: FLAT_HEADER_LEN - 1,
            })
        );

        let chunk = chunk_header(VERSION_MINOR, 0);
        assert_eq!(
            Reader::open(&chunk[..CHUNK_FILE_HEADER_LEN - 1]),
            Err(ReadError::Truncated {
                needed: CHUNK_FILE_HEADER_LEN,
                available: CHUNK_FILE_HEADER_LEN - 1,
            })
        );

        let mut bad_crc = flat;
        bad_crc[12] ^= 1;
        assert!(matches!(
            Reader::open(&bad_crc),
            Err(ReadError::HeaderCrcMismatch { .. })
        ));
    }

    /// 验证保留字节非零、次版本过高与未知标志位会被拒绝。
    #[test]
    fn rejects_reserved_bytes_and_unsupported_header_semantics() {
        for offset in [9, 10, 11] {
            let mut current = flat_header(VERSION_MINOR, 0);
            current[offset] = 1;
            let checksum = crc32(&current[..24]);
            current[24..28].copy_from_slice(&checksum.to_le_bytes());
            assert_eq!(
                Reader::open(&current),
                Err(ReadError::ReservedNonZero { offset })
            );
        }

        for offset in [10, 11, 36, 37, 38, 39] {
            let mut current = chunk_header(VERSION_MINOR, 0);
            current[offset] = 1;
            let checksum = crc32(&current[..40]);
            current[40..44].copy_from_slice(&checksum.to_le_bytes());
            assert_eq!(
                Reader::open(&current),
                Err(ReadError::ReservedNonZero { offset })
            );
        }

        let higher_minor = flat_file(VERSION_MINOR + 1, 0);
        assert!(matches!(
            Reader::open(&higher_minor),
            Err(ReadError::UnsupportedVersion { .. })
        ));

        let flagged = flat_file(VERSION_MINOR, 0x80);
        assert_eq!(
            Reader::open(&flagged),
            Err(ReadError::ReservedNonZero { offset: 7 })
        );
    }
}
