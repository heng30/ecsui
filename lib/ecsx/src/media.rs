//! 分区块媒体负载的公共线格式词汇。
//!
//! 分区块负载共享固定头部、目录、编码标识符，以及独立的元数据/DATA 校验和覆盖范围。
//! 各类型负载模块定义区段内容与物理存储要求。

use core::iter::FusedIterator;

pub(crate) mod coding;
mod data_scan;
pub(crate) mod index;
pub(crate) mod integrity;
mod layout;
pub use data_scan::WholeDataScan;
pub use layout::{MediaLayout, SectionScan};
mod metadata_scan;
use metadata_scan::MetadataCoverage;
pub use metadata_scan::MetadataScan;
pub(crate) mod selection;
pub(crate) use coding::{CODING_RECORD_LEN, CodingRecord, CodingTable, CodingTableError};
pub(crate) use index::{UnitIndex, UnitIndexEncoding, UnitIndexError};
pub(crate) use integrity::DataIntegrity;
pub use integrity::{
    DataCheckPlan, INTEGRITY_RECORD_LEN, IntegrityError, IntegrityRange, IntegrityRanges,
    IntegrityTable,
};
pub(crate) use selection::{UnitSelection, UnitSelectionEncoding, UnitSelectionError};

use crate::crc32::Crc32;
use crate::wire::{read_u16_le, read_u32_le};

/// 媒体负载头部的固定字节长度。
pub const MEDIA_HEADER_LEN: usize = 8;
/// 单个区段目录记录的字节长度。
pub const MEDIA_SECTION_LEN: usize = 12;
/// 校验和尾字段的字节长度。
pub const MEDIA_CRC_LEN: usize = 4;
/// 支持的媒体负载格式版本号。
pub const MEDIA_VERSION: u8 = 1;

pub(crate) mod output;

/// 媒体负载的开放标志位。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct MediaFlags(u8);

impl MediaFlags {
    /// INTEGRITY 记录替代整段 DATA 校验和尾字段。
    pub const INDEXED_INTEGRITY: Self = Self(1);

    /// 判断是否启用索引式完整性校验（`INDEXED_INTEGRITY` 标志置位时返回 `true`）。
    pub const fn has_indexed_integrity(self) -> bool {
        self.0 & Self::INDEXED_INTEGRITY.0 != 0
    }
    /// 返回除已知标志位之外的未知位掩码。
    pub const fn unknown_bits(self) -> u8 {
        self.0 & !Self::INDEXED_INTEGRITY.0
    }

    /// 用原始位模式构造标志，保留未知位。
    pub const fn from_bits_retain(bits: u8) -> Self {
        Self(bits)
    }

    /// 返回原始位模式。
    pub const fn bits(self) -> u8 {
        self.0
    }
}

/// IMAGE 与 FONT 负载共享的开放区段标识符。
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MediaSectionKind(u16);

impl MediaSectionKind {
    /// 表面区段标识符。
    pub const SURFACE: Self = Self(0x0001);
    /// 采样平面区段标识符。
    pub const PLANES: Self = Self(0x0002);
    /// 编码方式区段标识符。
    pub const CODINGS: Self = Self(0x0003);
    /// 单元分组区段标识符。
    pub const UNIT_GROUPS: Self = Self(0x0004);
    /// 数据区段标识符。
    pub const DATA: Self = Self(0x0005);
    /// 索引式 IMAGE 采样平面引用的 RGBA 表项。
    pub const COLOR_TABLE: Self = Self(0x0006);

    /// 单元索引区段标识符。
    pub const UNIT_INDEX: Self = Self(0x0007);
    /// 完整性校验表区段标识符。
    pub const INTEGRITY: Self = Self(0x0008);

    /// 字体字面区段标识符。
    pub const FACE: Self = Self(0x0010);
    /// 字符映射索引区段标识符。
    pub const CMAP_INDEX: Self = Self(0x0011);
    /// 字形表示区段标识符。
    pub const REPRESENTATIONS: Self = Self(0x0012);
    /// 字形前进量区段标识符。
    pub const ADVANCES: Self = Self(0x0013);
    /// 图集映射区段标识符。
    pub const ATLAS_MAPS: Self = Self(0x0014);
    /// 表面分组区段标识符。
    pub const SURFACE_GROUPS: Self = Self(0x0015);
    /// 字形 ID 区段标识符。
    pub const GLYPH_IDS: Self = Self(0x0016);
    /// 光栅度量区段标识符。
    pub const RASTER_METRICS: Self = Self(0x0017);
    /// 整形区段标识符。
    pub const SHAPING: Self = Self(0x0018);

    /// 帧序列区段标识符。
    pub const SEQUENCE: Self = Self(0x0021);
    /// 帧映射区段标识符。
    pub const FRAME_MAP: Self = Self(0x0022);
    /// 帧时序区段标识符。
    pub const FRAME_TIMING: Self = Self(0x0023);
    /// 帧合成区段标识符。
    pub const FRAME_COMPOSITION: Self = Self(0x0024);
    /// 关键帧索引区段标识符。
    pub const KEYFRAME_INDEX: Self = Self(0x0025);

    /// 从原始 `u16` 构造区段标识符，`0` 返回 `None`。
    pub const fn new(value: u16) -> Option<Self> {
        if value == 0 { None } else { Some(Self(value)) }
    }

    /// 返回区段标识符的原始 `u16` 值。
    pub const fn raw(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for MediaSectionKind {
    type Error = InvalidMediaSectionKind;

    /// 将 `u16` 转换为 `MediaSectionKind`，`0` 视为无效。
    fn try_from(value: u16) -> Result<Self, Self::Error> {
        Self::new(value).ok_or(InvalidMediaSectionKind)
    }
}

impl From<MediaSectionKind> for u16 {
    /// 返回区段标识符的原始 `u16` 值。
    fn from(value: MediaSectionKind) -> Self {
        value.raw()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidMediaSectionKind;

/// 附着在单个区段目录项上的开放标志位。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct MediaSectionFlags(u16);

impl MediaSectionFlags {
    /// 无标志。
    pub const NONE: Self = Self(0);
    /// 读者必须理解该区段才能暴露类型化负载。
    pub const REQUIRED: Self = Self(1);

    /// 用原始位模式构造标志，保留未知位。
    pub const fn from_bits_retain(bits: u16) -> Self {
        Self(bits)
    }

    /// 返回原始位模式。
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// 判断 `REQUIRED` 标志是否置位。
    pub const fn is_required(self) -> bool {
        self.0 & Self::REQUIRED.0 != 0
    }
}

/// 公共媒体标识与元数据校验和。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaHeader {
    flags: MediaFlags,
    section_count: u16,
    metadata_crc32: u32,
}

impl MediaHeader {
    /// 返回媒体头部标志位。
    pub const fn flags(self) -> MediaFlags {
        self.flags
    }
    /// 返回区段目录项数量。
    pub const fn section_count(self) -> u16 {
        self.section_count
    }
    /// 返回元数据 CRC32 校验和。
    #[cfg(test)]
    const fn metadata_crc32(self) -> u32 {
        self.metadata_crc32
    }

    /// 从已校验的 8 字节头部解析头部字段。
    fn read(bytes: &[u8]) -> Self {
        Self {
            flags: MediaFlags::from_bits_retain(bytes[1]),
            section_count: read_u16_le(bytes, 2).expect("validated media header"),
            metadata_crc32: read_u32_le(bytes, 4).expect("validated media header"),
        }
    }
}

/// 单个区段体解码后的目录记录。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaSectionDescriptor {
    kind: MediaSectionKind,
    flags: MediaSectionFlags,
    offset: u32,
    size: u32,
}

impl MediaSectionDescriptor {
    /// 返回区段类型。
    pub const fn kind(self) -> MediaSectionKind {
        self.kind
    }

    /// 返回区段标志位。
    pub const fn flags(self) -> MediaSectionFlags {
        self.flags
    }

    /// 返回区段体相对负载起点的字节偏移。
    pub const fn offset(self) -> u32 {
        self.offset
    }

    /// 存储的区段体字节长度。
    pub const fn size(self) -> u32 {
        self.size
    }

    /// 从 12 字节目录记录解析描述符；长度不足或类型无效时返回 `None`。
    fn read(bytes: &[u8]) -> Option<Self> {
        Some(Self {
            kind: MediaSectionKind::new(read_u16_le(bytes, 0)?)?,
            flags: MediaSectionFlags::from_bits_retain(read_u16_le(bytes, 2)?),
            offset: read_u32_le(bytes, 4)?,
            size: read_u32_le(bytes, 8)?,
        })
    }
}

/// 打开或校验公共媒体负载时的失败原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum MediaPayloadError {
    Truncated {
        needed: usize,
        available: usize,
    },
    UnsupportedVersion(u8),
    InvalidDataRange,
    MissingIntegrityTable,
    UnexpectedIntegrityTable,
    DuplicateIntegrityTable,
    IntegrityTableMustBeRequired,
    Integrity(IntegrityError),
    RangeCrcMismatch {
        offset: u32,
        expected: u32,
        actual: u32,
    },
    MetadataCrcMismatch {
        expected: u32,
        actual: u32,
    },

    SectionTableOutOfBounds,
    InvalidSectionKind {
        index: u16,
    },
    SectionBeforeBodies {
        index: u16,
        offset: u32,
        minimum: u32,
    },
    SectionOutOfBounds {
        index: u16,
        offset: u32,
        size: u32,
    },
    SectionsOutOfOrder {
        previous: u16,
        next: u16,
    },
    SectionsOverlap {
        previous: u16,
        next: u16,
    },
    DataOffsetUnaligned {
        index: u16,
        absolute_offset: u32,
        alignment: crate::ByteAlignment,
    },
    DataCrcMismatch {
        expected: u32,
        actual: u32,
    },
    SizeOverflow,
}

/// 借用且已校验的公共媒体负载。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaPayload<'a> {
    payload: &'a [u8],
    header: MediaHeader,
    directory: &'a [u8],
    integrity: Option<IntegrityTable<'a>>,
}

impl<'a> MediaPayload<'a> {
    /// 返回整个负载的字节长度。
    pub(crate) const fn payload_len(self) -> usize {
        self.payload.len()
    }
    /// 返回整个负载的原始字节切片。
    pub(crate) const fn payload_bytes(self) -> &'a [u8] {
        self.payload
    }
    /// 返回区段目录的原始字节切片。
    pub(crate) const fn directory_bytes(self) -> &'a [u8] {
        self.directory
    }
    /// 用已校验的负载、头部、目录与完整性表直接构造实例。
    pub(crate) const fn from_validated_parts(
        payload: &'a [u8],
        header: MediaHeader,
        directory: &'a [u8],
        integrity: Option<IntegrityTable<'a>>,
    ) -> Self {
        Self {
            payload,
            header,
            directory,
            integrity,
        }
    }
    /// 打开元数据，不读取也不校验 DATA 体。
    ///
    /// 校验区段边界与元数据 CRC（包含存储的 DATA 校验和）。
    /// 在消费整个 DATA 覆盖范围前应先调用 `validate_data`。
    /// 此切片 API 不执行流式文件读取。
    pub fn open(payload: &'a [u8]) -> Result<Self, MediaPayloadError> {
        let media = Self::parse(payload)?;
        let actual = media.metadata_crc();
        let expected = media.header.metadata_crc32;
        if actual != expected {
            return Err(MediaPayloadError::MetadataCrcMismatch { expected, actual });
        }
        Ok(media)
    }

    /// 解析并校验负载头部、区段目录与可选的完整性表。
    fn parse(payload: &'a [u8]) -> Result<Self, MediaPayloadError> {
        let layout = MediaLayout::parse(payload, payload.len())?;
        let header = layout.header();
        let directory = &payload[layout.directory_range()];
        let mut scan = layout.sections();
        for record in directory.chunks_exact(MEDIA_SECTION_LEN) {
            scan.accept(record)?;
        }
        let mut media = Self {
            payload,
            header,
            directory,
            integrity: None,
        };
        let mut tables = media.sections_of_kind(MediaSectionKind::INTEGRITY);
        let section = tables.next();
        integrity::check_table(
            header.flags.has_indexed_integrity(),
            section.map(|section| section.descriptor()),
            tables.next().is_some(),
        )?;
        if let Some(section) = section {
            let table =
                IntegrityTable::open(section.bytes()).map_err(MediaPayloadError::Integrity)?;
            table
                .validate_coverage(media)
                .map_err(MediaPayloadError::Integrity)?;
            media.integrity = Some(table);
        }
        Ok(media)
    }

    /// 校验所有声明的覆盖范围，DATA 体仅扫描一次。
    ///
    /// 排除元数据与区段间填充。仅成功打开元数据并不能确立 DATA 完整性。
    pub fn validate_data(self) -> Result<(), MediaPayloadError> {
        if let Some(table) = self.integrity {
            for range in table.iter() {
                self.validate_integrity_range(range)?;
            }
            return Ok(());
        }
        let expected = read_u32_le(self.payload, self.payload.len() - MEDIA_CRC_LEN)
            .expect("validated DATA checksum trailer");
        let actual = self.data_crc();
        data_scan::verify_checksum(expected, actual)
    }

    /// 返回索引式覆盖范围；整段 DATA 校验和形式返回 `None`。
    pub const fn integrity(self) -> Option<IntegrityTable<'a>> {
        self.integrity
    }

    /// 校验包含在单个 DATA 区段内的负载相对请求。
    ///
    /// 返回实际参与校验和的 DATA 字节数。索引式覆盖只校验相交记录；
    /// 整段 DATA 覆盖会扫描全部 DATA。空请求不校验任何 DATA 字节。
    /// 此操作不执行 I/O。
    pub fn validate_data_range(
        self,
        requested: core::ops::Range<u32>,
    ) -> Result<u32, MediaPayloadError> {
        let plan = self.data_check_plan(requested)?;
        let byte_len = plan.byte_len();
        plan.verify()?;
        Ok(byte_len)
    }

    /// 校验单个完整性范围的字节与 CRC32。
    fn validate_integrity_range(self, range: IntegrityRange) -> Result<(), MediaPayloadError> {
        let bytes = &self.payload[range.offset() as usize..range.range().end as usize];
        let mut check = range.check();
        check.accept(bytes)?;
        check.finish()
    }

    /// 计算全部 DATA 区段字节的 CRC32。
    fn data_crc(self) -> u32 {
        let mut crc = Crc32::new();
        for section in self.sections_of_kind(MediaSectionKind::DATA) {
            crc.update(section.bytes());
        }
        crc.finish()
    }

    /// 计算排除 DATA 区段后的元数据 CRC32。
    fn metadata_crc(self) -> u32 {
        let mut crc = Crc32::new();
        crc.update(&self.payload[..4]);
        let mut coverage = MetadataCoverage::new(self.payload.len());
        for section in self.sections_of_kind(MediaSectionKind::DATA) {
            crc.update(&self.payload[coverage.before_data(section.descriptor)]);
        }
        crc.update(&self.payload[coverage.tail()]);
        crc.finish()
    }

    /// 返回媒体头部。
    pub const fn header(self) -> MediaHeader {
        self.header
    }

    /// 以常数时间按序号借用目录项。
    ///
    /// 该索引不是某类型的第 n 次出现。DATA 完整性仍为独立检查，
    /// 不会创建解码后的目录数组或进行分配。
    pub fn get(self, index: usize) -> Option<MediaSection<'a>> {
        self.sections().nth(index)
    }

    /// 返回按物理顺序遍历全部区段的迭代器。
    pub fn sections(self) -> MediaSections<'a> {
        MediaSections {
            payload: self.payload,
            directory: self.directory,
            front: 0,
            back: usize::from(self.header.section_count),
            #[cfg(test)]
            reads: 0,
        }
    }

    /// 返回筛选指定区段类型的迭代器。
    pub fn sections_of_kind(self, kind: MediaSectionKind) -> MediaSectionsOfKind<'a> {
        MediaSectionsOfKind {
            sections: self.sections(),
            kind,
        }
    }

    /// 返回指定类型的首个区段，不存在时返回 `None`。
    pub fn section(self, kind: MediaSectionKind) -> Option<MediaSection<'a>> {
        self.sections_of_kind(kind).next()
    }

    /// 判断所有 DATA 区段的实际内存地址是否满足给定对齐。
    #[cfg(test)]
    fn data_addresses_are_aligned(self, alignment: crate::ByteAlignment) -> bool {
        self.sections_of_kind(MediaSectionKind::DATA)
            .all(|section| section.address_is_aligned(alignment))
    }

    /// 按显式放置要求校验 DATA 文件偏移。
    /// 每平面与运行时实际地址另有独立类型化检查。
    pub fn validate_file_alignment(
        self,
        payload_file_offset: u32,
        alignment: crate::ByteAlignment,
    ) -> Result<(), MediaPayloadError> {
        for section in self.sections_of_kind(MediaSectionKind::DATA) {
            let absolute_offset = payload_file_offset
                .checked_add(section.descriptor.offset)
                .ok_or(MediaPayloadError::SizeOverflow)?;
            if absolute_offset % alignment.get() != 0 {
                return Err(MediaPayloadError::DataOffsetUnaligned {
                    index: section.index,
                    absolute_offset,
                    alignment,
                });
            }
        }
        Ok(())
    }
}

/// 单个借用的区段体及其已校验描述符。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaSection<'a> {
    index: u16,
    descriptor: MediaSectionDescriptor,
    bytes: &'a [u8],
}

impl<'a> MediaSection<'a> {
    /// 返回区段在目录中的序号。
    #[cfg(test)]
    const fn index(self) -> u16 {
        self.index
    }

    /// 返回区段描述符。
    pub const fn descriptor(self) -> MediaSectionDescriptor {
        self.descriptor
    }

    /// 返回区段体字节切片。
    pub const fn bytes(self) -> &'a [u8] {
        self.bytes
    }

    /// 判断区段体起始地址是否满足给定对齐。
    #[cfg(test)]
    fn address_is_aligned(self, alignment: crate::ByteAlignment) -> bool {
        let alignment = usize::try_from(alignment.get()).expect("u32 fits usize");
        (self.bytes.as_ptr() as usize).is_multiple_of(alignment)
    }
}

/// 按物理顺序遍历每个区段的精确长度迭代器。
/// 直接向前/向后跳过时只读取被选中的描述符。
#[derive(Clone, Debug)]
pub struct MediaSections<'a> {
    payload: &'a [u8],
    directory: &'a [u8],
    front: usize,
    back: usize,
    #[cfg(test)]
    reads: usize,
}

impl<'a> MediaSections<'a> {
    /// 读取指定序号的区段；测试时统计读取次数。
    fn read(&mut self, index: usize) -> MediaSection<'a> {
        #[cfg(test)]
        {
            self.reads += 1;
        }
        let entry_start = index * MEDIA_SECTION_LEN;
        let descriptor = MediaSectionDescriptor::read(
            &self.directory[entry_start..entry_start + MEDIA_SECTION_LEN],
        )
        .expect("validated media section descriptor");
        let start = usize::try_from(descriptor.offset).expect("validated section offset");
        let size = usize::try_from(descriptor.size).expect("validated section size");
        MediaSection {
            index: u16::try_from(index).expect("section index fits u16"),
            descriptor,
            bytes: &self.payload[start..start + size],
        }
    }
}

impl<'a> Iterator for MediaSections<'a> {
    type Item = MediaSection<'a>;

    /// 返回下一个区段并按序推进。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let section = self.read(self.front);
        self.front += 1;
        Some(section)
    }

    /// 跳过 `n` 个区段后返回下一个；越界时耗尽迭代器。
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.front += n;
        self.next()
    }

    /// 返回剩余区段数量。
    fn count(self) -> usize {
        self.len()
    }

    /// 返回最后一个区段并耗尽迭代器。
    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }

    /// 返回精确的剩余数量。
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl DoubleEndedIterator for MediaSections<'_> {
    /// 返回前一个区段并逆向推进。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        Some(self.read(self.back))
    }

    /// 从尾部跳过 `n` 个区段后返回下一个；越界时耗尽迭代器。
    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.back -= n;
        self.next_back()
    }
}

impl ExactSizeIterator for MediaSections<'_> {
    /// 返回剩余区段数量。
    fn len(&self) -> usize {
        self.back - self.front
    }
}

impl FusedIterator for MediaSections<'_> {}

/// 筛选指定开放区段类型的迭代器。
#[derive(Clone, Debug)]
pub struct MediaSectionsOfKind<'a> {
    sections: MediaSections<'a>,
    kind: MediaSectionKind,
}

impl<'a> Iterator for MediaSectionsOfKind<'a> {
    type Item = MediaSection<'a>;

    /// 返回下一个匹配的区段。
    fn next(&mut self) -> Option<Self::Item> {
        self.sections
            .find(|section| section.descriptor.kind == self.kind)
    }
}

impl DoubleEndedIterator for MediaSectionsOfKind<'_> {
    /// 从尾部返回下一个匹配的区段。
    fn next_back(&mut self) -> Option<Self::Item> {
        self.sections
            .rfind(|section| section.descriptor.kind == self.kind)
    }
}

impl FusedIterator for MediaSectionsOfKind<'_> {}

/// 重新计算负载中的 DATA 与元数据校验和，供测试夹具使用。
#[cfg(test)]
pub(crate) fn refresh_checksums(payload: &mut [u8]) {
    let Ok(media) = MediaPayload::parse(payload) else {
        return;
    };
    if let Some(table) = media.integrity() {
        let section_offset = media
            .section(MediaSectionKind::INTEGRITY)
            .unwrap()
            .descriptor()
            .offset() as usize;
        let checksums: alloc::vec::Vec<_> = table
            .iter()
            .map(|range| {
                crate::crc32(&payload[range.offset() as usize..range.range().end as usize])
            })
            .collect();
        for (index, checksum) in checksums.into_iter().enumerate() {
            let field = section_offset + index * INTEGRITY_RECORD_LEN + 8;
            payload[field..field + 4].copy_from_slice(&checksum.to_le_bytes());
        }
    } else {
        let data_crc = media.data_crc();
        let end = payload.len() - MEDIA_CRC_LEN;
        payload[end..].copy_from_slice(&data_crc.to_le_bytes());
    }
    let metadata_crc = MediaPayload::parse(payload).unwrap().metadata_crc();
    payload[4..8].copy_from_slice(&metadata_crc.to_le_bytes());
}

#[cfg(test)]
#[path = "../tests/unit/media/tests.rs"]
mod tests;
