use crate::image::{ImageReadError, ImageRef};
use core::iter::FusedIterator;

use crate::frames::{FramesError, FramesView};
use crate::header::{CHUNK_FILE_HEADER_LEN, CHUNK_TABLE_ENTRY_LEN, ChunkFileHeader};
use crate::meta::{MetaDecodeError, MetaView};
use crate::palette::{PaletteDecodeError, PaletteView};
use crate::reader::ReadError;
use crate::scene::{Scene, VectorReadError};
use crate::wire::{read_u16_le, read_u32_le, slice};
use crate::{ChunkFlags, ChunkType, PayloadLimits};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct EntryRecord {
    pub(super) chunk_type: ChunkType,
    pub(super) flags: ChunkFlags,
    pub(super) payload_offset: u32,
    pub(super) payload_size: u32,
}

/// 从 16 字节目录记录字节中解码类型、flags、负载偏移与大小。
///
/// # 参数
/// - `record`: 指向以记录开头的切片，长度至少为 16。
///
/// # 返回值
/// 字段合法时返回 `Some(EntryRecord)`；类型为 0 或切片不足时返回 `None`。
fn decode_record(record: &[u8]) -> Option<EntryRecord> {
    Some(EntryRecord {
        chunk_type: ChunkType::new(read_u16_le(record, 0)?)?,
        flags: ChunkFlags::from_bits_retain(read_u16_le(record, 2)?),
        payload_offset: read_u32_le(record, 4)?,
        payload_size: read_u32_le(record, 8)?,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ChunkTableMeta {
    offset: usize,
    count: usize,
}

impl ChunkTableMeta {
    /// 逐条校验目录中的全部记录，包括截断、保留字节、类型与负载边界。
    ///
    /// # 参数
    /// - `bytes`: 包含目录的源字节切片。
    /// - `file_size`: 声明的文件逻辑长度。
    ///
    /// # 错误
    /// 任一条目截断、类型无效、保留字节非零、负载越界或与头部/目录重叠时返回对应的 `ReadError`。
    pub(super) fn validate_records(self, bytes: &[u8], file_size: usize) -> Result<(), ReadError> {
        let file_size = u32::try_from(file_size).map_err(|_| ReadError::SizeOverflow)?;
        for index in 0..self.count {
            let record_offset = self.record_offset(index)?;
            let record =
                slice(bytes, record_offset, CHUNK_TABLE_ENTRY_LEN).ok_or(ReadError::Truncated {
                    needed: record_offset.saturating_add(CHUNK_TABLE_ENTRY_LEN),
                    available: bytes.len(),
                })?;
            self.validate_record(record, index, file_size)?;
        }
        Ok(())
    }

    /// 从分块文件头部与最大分块数构造目录元数据并校验范围。
    ///
    /// # 参数
    /// - `header`: 已解析的分块文件头部。
    /// - `max_chunks`: 允许的最大分块数。
    ///
    /// # 返回值
    /// 成功时返回目录偏移与条目数。
    ///
    /// # 错误
    /// 分块数超限、目录位于头部内、长度溢出或目录超出文件时返回对应的 `ReadError`。
    pub(super) fn from_header(header: ChunkFileHeader, max_chunks: u16) -> Result<Self, ReadError> {
        if header.chunk_count > max_chunks {
            return Err(ReadError::TooManyChunks {
                count: header.chunk_count,
                limit: max_chunks,
            });
        }
        if header.chunk_table_offset < CHUNK_FILE_HEADER_LEN as u32 {
            return Err(ReadError::ChunkTableBeforeHeader {
                offset: header.chunk_table_offset,
            });
        }
        let offset =
            usize::try_from(header.chunk_table_offset).map_err(|_| ReadError::SizeOverflow)?;
        let count = usize::from(header.chunk_count);
        let table_len = count
            .checked_mul(CHUNK_TABLE_ENTRY_LEN)
            .ok_or(ReadError::SizeOverflow)?;
        let table_end = offset
            .checked_add(table_len)
            .ok_or(ReadError::SizeOverflow)?;
        if usize::try_from(header.file_size).map_err(|_| ReadError::SizeOverflow)? < table_end {
            return Err(ReadError::ChunkTableOutOfBounds {
                offset: header.chunk_table_offset,
                count: header.chunk_count,
                file_size: header.file_size,
            });
        }

        Ok(Self { offset, count })
    }

    /// 计算指定条目索引对应的文件绝对记录偏移。
    ///
    /// # 参数
    /// - `index`: 目录条目索引。
    ///
    /// # 返回值
    /// 成功时返回目录起始偏移加上索引乘以记录长度。
    ///
    /// # 错误
    /// 索引越界或偏移计算溢出时返回 `ReadError::SizeOverflow`。
    pub(super) fn record_offset(self, index: usize) -> Result<usize, ReadError> {
        if index >= self.count {
            return Err(ReadError::SizeOverflow);
        }
        self.offset
            .checked_add(
                index
                    .checked_mul(CHUNK_TABLE_ENTRY_LEN)
                    .ok_or(ReadError::SizeOverflow)?,
            )
            .ok_or(ReadError::SizeOverflow)
    }

    // `record` 是一个读取窗口；负载边界属于逻辑文件。
    /// 用逻辑文件长度校验一条目录记录。
    ///
    /// # 参数
    /// - `record`: 从该索引位置开始的至少 16 字节读取窗口。
    /// - `index`: 目录条目索引，用于错误报告。
    /// - `file_size`: 声明的文件逻辑长度。
    ///
    /// # 返回值
    /// 校验通过时返回解码后的 `EntryRecord`。
    ///
    /// # 错误
    /// 记录截断、保留字节非零、类型无效、负载越界或与头部/目录重叠时返回对应的 `ReadError`。
    pub(super) fn validate_record(
        self,
        record: &[u8],
        index: usize,
        file_size: u32,
    ) -> Result<EntryRecord, ReadError> {
        let record_offset = self.record_offset(index)?;
        if record.len() < CHUNK_TABLE_ENTRY_LEN {
            return Err(ReadError::Truncated {
                needed: record_offset.saturating_add(CHUNK_TABLE_ENTRY_LEN),
                available: record_offset.saturating_add(record.len()),
            });
        }
        if let Some(relative) = record[12..16].iter().position(|&byte| byte != 0) {
            return Err(ReadError::ReservedNonZero {
                offset: record_offset + 12 + relative,
            });
        }
        let decoded = decode_record(record).ok_or(ReadError::InvalidChunkType)?;
        let out_of_bounds = ReadError::ChunkPayloadOutOfBounds {
            index: index as u16,
            offset: decoded.payload_offset,
            size: decoded.payload_size,
        };
        let payload_end = decoded
            .payload_offset
            .checked_add(decoded.payload_size)
            .ok_or_else(|| out_of_bounds.clone())?;
        if payload_end > file_size {
            return Err(out_of_bounds);
        }
        let payload_start =
            usize::try_from(decoded.payload_offset).map_err(|_| ReadError::SizeOverflow)?;
        let payload_end = usize::try_from(payload_end).map_err(|_| ReadError::SizeOverflow)?;
        if overlaps_or_points_into(payload_start, payload_end, 0, CHUNK_FILE_HEADER_LEN) {
            return Err(ReadError::ChunkPayloadOverlapsHeader {
                index: index as u16,
                offset: decoded.payload_offset,
                size: decoded.payload_size,
            });
        }
        let table_end = self.offset + self.count * CHUNK_TABLE_ENTRY_LEN;
        if overlaps_or_points_into(payload_start, payload_end, self.offset, table_end) {
            return Err(ReadError::ChunkPayloadOverlapsTable {
                index: index as u16,
                offset: decoded.payload_offset,
                size: decoded.payload_size,
            });
        }
        Ok(decoded)
    }
}

/// 判断范围是否与结构区间重叠，或空范围是否落在结构区间内。
///
/// # 参数
/// - `range_start`: 待检查范围的起始偏移。
/// - `range_end`: 待检查范围的结束偏移。
/// - `structure_start`: 结构区间起始偏移。
/// - `structure_end`: 结构区间结束偏移。
///
/// # 返回值
/// 空结构区间恒返回 `false`；待检查范围非空时检查区间相交，空范围时检查起点是否落在结构区间内。
fn overlaps_or_points_into(
    range_start: usize,
    range_end: usize,
    structure_start: usize,
    structure_end: usize,
) -> bool {
    if structure_start == structure_end {
        return false;
    }
    if range_start == range_end {
        return structure_start <= range_start && range_start < structure_end;
    }
    range_start < structure_end && structure_start < range_end
}

/// 一条绑定到源字节的 MIRX 分块表记录。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkRef<'a> {
    index: usize,
    chunk_type: ChunkType,
    flags: ChunkFlags,
    payload_offset: u32,
    payload: &'a [u8],
}

impl<'a> ChunkRef<'a> {
    /// 返回该记录在分块表中的索引。
    pub const fn index(&self) -> usize {
        self.index
    }

    /// 返回分块类型。
    pub const fn chunk_type(&self) -> ChunkType {
        self.chunk_type
    }

    /// 返回分块标志位。
    pub const fn flags(&self) -> ChunkFlags {
        self.flags
    }

    /// 返回负载在文件中的绝对偏移。
    pub const fn payload_offset(&self) -> u32 {
        self.payload_offset
    }

    /// 返回绑定到源字节的负载切片。
    pub const fn payload(&self) -> &'a [u8] {
        self.payload
    }

    /// 当该记录为 IMAGE 类型时返回借用的 IMAGE 视图。
    ///
    /// RAW 在文件原位暴露已校验的样本数据。编码元数据保留该位置，供显式的分组、完整性与解码检查使用。其他类型返回 `Ok(None)`，不解释其负载字节。
    pub fn image(&self) -> Result<Option<ImageRef<'a>>, ImageReadError> {
        if self.chunk_type != ChunkType::IMAGE {
            return Ok(None);
        }
        ImageRef::open_at(self.payload, self.payload_offset).map(Some)
    }

    /// 借用一个 FONT 字面并保留其在文件中的位置，不扫描 DATA。
    /// 其他分块类型返回 `Ok(None)`，不解释其负载。
    pub fn font(
        &self,
        limits: &PayloadLimits,
    ) -> Result<Option<crate::font::FontView<'a>>, crate::font::FontError> {
        if self.chunk_type != ChunkType::FONT {
            return Ok(None);
        }
        crate::font::FontView::open_at(self.payload, self.payload_offset, limits).map(Some)
    }

    /// 当该记录为 FONT 类型时解码一个拥有的 FONT 值，并一并校验其在容器文件中的对齐。
    /// 其他分块类型返回 `Ok(None)`，不解释其负载。
    pub fn decode_font(
        &self,
        limits: &PayloadLimits,
    ) -> Result<Option<crate::font::Font>, crate::font::FontError> {
        if self.chunk_type != ChunkType::FONT {
            return Ok(None);
        }
        crate::font::Font::decode_at_with_limits(self.payload, Some(self.payload_offset), limits)
            .map(Some)
    }

    /// 当该记录为 `VECTOR` 类型时返回经预检校验的零拷贝视图。
    /// 其他分块类型返回 `Ok(None)`。
    pub fn vector(
        &self,
        limits: &PayloadLimits,
    ) -> Result<Option<crate::scene::VectorView<'a>>, VectorReadError> {
        if self.chunk_type != ChunkType::VECTOR {
            return Ok(None);
        }
        crate::scene::VectorView::open(self.payload, limits).map(Some)
    }

    /// 当该记录为 MODULE 类型时返回零拷贝的 `MODULE` 视图。
    /// 其他分块类型返回 `Ok(None)`，不解释其负载。
    pub fn module(
        &self,
    ) -> Result<Option<crate::module::ModuleRef<'a>>, crate::module::ModuleReadError> {
        if self.chunk_type != ChunkType::MODULE {
            return Ok(None);
        }
        crate::module::ModuleRef::open(self.payload).map(Some)
    }

    /// 当该记录为 META 类型时返回借用的 META 视图。
    ///
    /// 其他分块类型返回 `Ok(None)`，不解释其负载字节。
    pub fn meta(&self, limits: &PayloadLimits) -> Result<Option<MetaView<'a>>, MetaDecodeError> {
        if self.chunk_type != ChunkType::META {
            return Ok(None);
        }
        MetaView::open_payload(self.payload, limits).map(Some)
    }

    /// 当该记录为 PALETTE 类型时返回借用的 PALETTE 视图。
    ///
    /// 其他分块类型返回 `Ok(None)`，不解释其负载字节。
    pub fn palette(
        &self,
        limits: &PayloadLimits,
    ) -> Result<Option<PaletteView<'a>>, PaletteDecodeError> {
        if self.chunk_type != ChunkType::PALETTE {
            return Ok(None);
        }
        PaletteView::open_payload(self.payload, limits).map(Some)
    }

    /// 当该记录为 FRAMES 类型时返回借用的 FRAMES 视图。
    ///
    /// 其他分块类型返回 `Ok(None)`，不解释其负载字节。
    pub fn frames(&self, limits: &PayloadLimits) -> Result<Option<FramesView<'a>>, FramesError> {
        if self.chunk_type != ChunkType::FRAMES {
            return Ok(None);
        }
        FramesView::open_at(self.payload, self.payload_offset, limits).map(Some)
    }

    /// 当该记录为 VECTOR 类型时解码一个拥有的 VECTOR 场景。
    pub fn decode_vector(&self, limits: &PayloadLimits) -> Result<Option<Scene>, VectorReadError> {
        if self.chunk_type != ChunkType::VECTOR {
            return Ok(None);
        }
        Scene::decode_with_limits(self.payload, limits).map(Some)
    }
}

/// 对已校验 CHUNK 表的惰性、零分配迭代器。
#[derive(Clone, Debug)]
pub struct EntryIter<'a> {
    bytes: &'a [u8],
    table_offset: usize,
    front: usize,
    back: usize,
}

impl<'a> EntryIter<'a> {
    /// 基于源字节与目录元数据构造从头到尾的迭代器。
    ///
    /// # 参数
    /// - `bytes`: 已通过 `Reader::open` 校验的源字节。
    /// - `table`: 目录偏移与条目数。
    pub(crate) const fn new(bytes: &'a [u8], table: ChunkTableMeta) -> Self {
        Self {
            bytes,
            table_offset: table.offset,
            front: 0,
            back: table.count,
        }
    }

    /// 构造不产出任何条目的空迭代器（用于 FLAT 源）。
    ///
    /// # 参数
    /// - `bytes`: 源字节切片。
    pub(crate) const fn empty(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            table_offset: 0,
            front: 0,
            back: 0,
        }
    }

    /// 解码目录中指定索引的记录并绑定其负载切片。
    ///
    /// # 参数
    /// - `index`: 目录条目索引，必须小于条目数。
    ///
    /// # 返回值
    /// 指向源字节的 `ChunkRef`。
    ///
    /// # Panic
    /// 当索引、目录偏移或记录未经 `Reader::open` 校验而越界时，相关 `expect` 会 panic。
    fn decode(&self, index: usize) -> ChunkRef<'a> {
        let record_offset = self
            .table_offset
            .checked_add(
                index
                    .checked_mul(CHUNK_TABLE_ENTRY_LEN)
                    .expect("validated CHUNK table index"),
            )
            .expect("validated CHUNK table offset");
        let record = slice(self.bytes, record_offset, CHUNK_TABLE_ENTRY_LEN)
            .expect("Reader::open validated every CHUNK record");
        let decoded =
            decode_record(record).expect("Reader::open validated every CHUNK record field");
        let payload = slice(
            self.bytes,
            usize::try_from(decoded.payload_offset).expect("validated CHUNK payload offset"),
            usize::try_from(decoded.payload_size).expect("validated CHUNK payload size"),
        )
        .expect("Reader::open validated every CHUNK payload range");
        ChunkRef {
            index,
            chunk_type: decoded.chunk_type,
            flags: decoded.flags,
            payload_offset: decoded.payload_offset,
            payload,
        }
    }
}

impl<'a> Iterator for EntryIter<'a> {
    type Item = ChunkRef<'a>;

    /// 从前往后取出下一条记录，耗尽后返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        Some(self.decode(index))
    }

    /// 返回剩余条目的精确数量作为大小提示。
    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.back - self.front;
        (remaining, Some(remaining))
    }
}

impl DoubleEndedIterator for EntryIter<'_> {
    /// 从后往前取出下一条记录，耗尽后返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        Some(self.decode(self.back))
    }
}

impl ExactSizeIterator for EntryIter<'_> {}

#[cfg(test)]
mod range_tests {
    use super::*;
    use crate::{Reader, encode_chunks};

    /// 断言孤立记录校验与完整源解析对负载范围执行一致的约束。
    #[test]
    fn isolated_records_and_complete_sources_enforce_identical_ranges() {
        let original = encode_chunks(&[(crate::header::chunk_type::META, 0, b"payload")]);
        let file = crate::reader::parse_file_header(&original).unwrap();
        let header = crate::reader::parse_chunk_header(&original, file).unwrap();
        let table = ChunkTableMeta::from_header(header, 1).unwrap();
        let start = table.record_offset(0).unwrap();
        for offset in [0, 43, 44, 59, 60, 61, header.file_size, u32::MAX] {
            for size in [0, 1, 7, u32::MAX] {
                let mut bytes = original.clone();
                bytes[start + 4..start + 8].copy_from_slice(&offset.to_le_bytes());
                bytes[start + 8..start + 12].copy_from_slice(&size.to_le_bytes());
                let bounded = table.validate_record(&bytes[start..start + 16], 0, header.file_size);
                assert_eq!(bounded.err(), Reader::open(&bytes).err());
            }
        }
        let mut record = [0; CHUNK_TABLE_ENTRY_LEN];
        record.copy_from_slice(&original[start..start + CHUNK_TABLE_ENTRY_LEN]);
        record[15] = 1;
        assert_eq!(
            table.validate_record(&record, 0, header.file_size),
            Err(ReadError::ReservedNonZero { offset: start + 15 })
        );
        assert_eq!(
            table.validate_record(&record[..15], 0, header.file_size),
            Err(ReadError::Truncated {
                needed: start + 16,
                available: start + 15,
            })
        );
    }

    /// 断言孤立目录校验不要求负载存储实际存在。
    #[test]
    fn isolated_table_validation_does_not_require_payload_storage() {
        let bytes = encode_chunks(&[(crate::header::chunk_type::META, 0, b"")]);
        let file = crate::reader::parse_file_header(&bytes).unwrap();
        let mut header = crate::reader::parse_chunk_header(&bytes, file).unwrap();
        header.file_size = u32::MAX;
        let table = ChunkTableMeta::from_header(header, 1).unwrap();
        let mut record = [0; CHUNK_TABLE_ENTRY_LEN];
        record[..2].copy_from_slice(&crate::header::chunk_type::META.to_le_bytes());
        record[4..8].copy_from_slice(&(u32::MAX - 8).to_le_bytes());
        record[8..12].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(
            table
                .validate_record(&record, 0, header.file_size)
                .unwrap()
                .payload_size,
            8
        );
        assert!(table.record_offset(1).is_err());
        assert!(table.record_offset(usize::MAX).is_err());
        assert_eq!(
            core::mem::size_of::<ChunkTableMeta>(),
            2 * core::mem::size_of::<usize>()
        );
    }
}
impl FusedIterator for EntryIter<'_> {}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;
    use crate::header::{CHUNK_FILE_HEADER_LEN, chunk_type};
    use crate::{ReadOptions, Reader, crc32, encode_chunks};

    /// 断言能从两个方向迭代绑定源字节的记录，并保持切片身份。
    #[test]
    fn iterates_source_bound_records_in_both_directions() {
        let bytes = encode_chunks(&[(0xbeef, 0xa500, b"abc"), (chunk_type::IMAGE, 0, b"xy")]);
        let reader = Reader::open(&bytes).unwrap();
        let mut entries = reader.chunks();
        assert_eq!(entries.len(), 2);

        let first = entries.next().unwrap();
        assert_eq!(first.index(), 0);
        assert_eq!(first.chunk_type().raw(), 0xbeef);
        assert_eq!(first.flags().bits(), 0xa500);
        assert_eq!(first.payload(), b"abc");
        assert_eq!(
            first.payload().as_ptr(),
            bytes[first.payload_offset() as usize..].as_ptr()
        );

        let mut clone = entries.clone();
        assert_eq!(clone.next().unwrap().index(), 1);
        assert_eq!(clone.next(), None);
        assert_eq!(entries.len(), 1);

        let last = entries.next_back().unwrap();
        assert_eq!(last.index(), 1);
        assert_eq!(last.chunk_type(), ChunkType::IMAGE);
        assert_eq!(last.payload(), b"xy");
        assert_eq!(entries.len(), 0);
        assert_eq!(entries.next(), None);
        assert_eq!(entries.next_back(), None);
    }

    /// 断言打开阶段拒绝越界目录、类型 0 与非零保留字节。
    #[test]
    fn rejects_table_bounds_type_zero_and_reserved_bytes_during_open() {
        let valid = encode_chunks(&[(chunk_type::META, 0, b"a"), (chunk_type::FONT, 0, b"b")]);
        let table_end = CHUNK_FILE_HEADER_LEN + 2 * CHUNK_TABLE_ENTRY_LEN;
        let mut truncated_table = valid[..table_end - 1].to_vec();
        let truncated_len = truncated_table.len() as u32;
        truncated_table[16..20].copy_from_slice(&truncated_len.to_le_bytes());
        let checksum = crc32(&truncated_table[..40]);
        truncated_table[40..44].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(
            Reader::open(&truncated_table),
            Err(ReadError::ChunkTableOutOfBounds {
                offset: CHUNK_FILE_HEADER_LEN as u32,
                count: 2,
                file_size: table_end as u32 - 1,
            })
        );

        let mut before_header = encode_chunks(&[]);
        before_header[12..16].copy_from_slice(&8u32.to_le_bytes());
        let checksum = crc32(&before_header[..40]);
        before_header[40..44].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(
            Reader::open(&before_header),
            Err(ReadError::ChunkTableBeforeHeader { offset: 8 })
        );

        let mut type_zero = valid.clone();
        type_zero[CHUNK_FILE_HEADER_LEN..CHUNK_FILE_HEADER_LEN + 2]
            .copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(Reader::open(&type_zero), Err(ReadError::InvalidChunkType));

        for relative in 12..16 {
            let mut reserved = valid.clone();
            let bad_offset = CHUNK_FILE_HEADER_LEN + CHUNK_TABLE_ENTRY_LEN + relative;
            reserved[bad_offset] = 1;
            assert_eq!(
                Reader::open(&reserved),
                Err(ReadError::ReservedNonZero { offset: bad_offset })
            );
        }
    }

    /// 断言在迭代开始前就拒绝所有非法负载范围。
    #[test]
    fn rejects_every_bad_payload_before_iteration() {
        let mut bytes =
            encode_chunks(&[(chunk_type::META, 0, b"ok"), (chunk_type::FONT, 0, b"bad")]);
        let second = CHUNK_FILE_HEADER_LEN + CHUNK_TABLE_ENTRY_LEN;
        let offset = bytes.len() as u32 - 1;
        let size = 2u32;
        bytes[second + 4..second + 8].copy_from_slice(&offset.to_le_bytes());
        bytes[second + 8..second + 12].copy_from_slice(&size.to_le_bytes());
        assert_eq!(
            Reader::open(&bytes),
            Err(ReadError::ChunkPayloadOutOfBounds {
                index: 1,
                offset,
                size,
            })
        );

        let mut overflow = encode_chunks(&[(chunk_type::META, 0, b"")]);
        overflow[CHUNK_FILE_HEADER_LEN + 4..CHUNK_FILE_HEADER_LEN + 8]
            .copy_from_slice(&u32::MAX.to_le_bytes());
        overflow[CHUNK_FILE_HEADER_LEN + 8..CHUNK_FILE_HEADER_LEN + 12]
            .copy_from_slice(&1u32.to_le_bytes());
        assert!(matches!(
            Reader::open(&overflow),
            Err(ReadError::ChunkPayloadOutOfBounds { index: 0, .. })
        ));

        let mut bad_start = encode_chunks(&[(chunk_type::META, 0, b"")]);
        let offset = bad_start.len() as u32 + 1;
        bad_start[CHUNK_FILE_HEADER_LEN + 4..CHUNK_FILE_HEADER_LEN + 8]
            .copy_from_slice(&offset.to_le_bytes());
        assert_eq!(
            Reader::open(&bad_start),
            Err(ReadError::ChunkPayloadOutOfBounds {
                index: 0,
                offset,
                size: 0,
            })
        );
    }

    /// 断言读取选项与默认分块数上限都会被遵守。
    #[test]
    fn honors_chunk_limits() {
        let bytes = encode_chunks(&[(chunk_type::META, 0, b"a"), (chunk_type::FONT, 0, b"b")]);
        let options = ReadOptions::new().with_max_chunks(1);
        assert_eq!(
            Reader::open_with(&bytes, &options),
            Err(ReadError::TooManyChunks { count: 2, limit: 1 })
        );

        let over_default = usize::from(ReadOptions::DEFAULT_MAX_CHUNKS) + 1;
        let chunks = vec![(chunk_type::META, 0, b"" as &[u8]); over_default];
        let bytes = encode_chunks(&chunks);
        assert_eq!(
            Reader::open(&bytes),
            Err(ReadError::TooManyChunks {
                count: over_default as u16,
                limit: ReadOptions::DEFAULT_MAX_CHUNKS,
            })
        );
        let options = ReadOptions::new().with_max_chunks(over_default as u16);
        assert_eq!(options.max_chunks(), over_default as u16);
        assert_eq!(
            Reader::open_with(&bytes, &options).unwrap().chunks().len(),
            over_default
        );
    }

    /// 断言空负载与重复分块类型都会被保留。
    #[test]
    fn empty_payloads_and_duplicate_types_are_preserved() {
        let bytes = encode_chunks(&[(chunk_type::META, 0, b""), (chunk_type::META, 0x8000, b"x")]);
        let reader = Reader::open(&bytes).unwrap();
        let mut entries = reader.chunks();
        assert_eq!(entries.next().unwrap().payload(), b"");
        assert_eq!(entries.next().unwrap().flags().bits(), 0x8000);
    }

    /// 断言接受主类型为 0 以及恰好在文件末尾结束的负载。
    #[test]
    fn accepts_primary_type_zero_and_payloads_ending_at_eof() {
        let mut bytes =
            encode_chunks(&[(chunk_type::META, 0, b"tail"), (chunk_type::FONT, 0, b"")]);
        bytes[20..22].copy_from_slice(&0u16.to_le_bytes());
        let checksum = crc32(&bytes[..40]);
        bytes[40..44].copy_from_slice(&checksum.to_le_bytes());

        let reader = Reader::open(&bytes).unwrap();
        let entries = reader.chunks().collect::<alloc::vec::Vec<_>>();
        assert_eq!(entries[0].payload(), b"tail");
        assert_eq!(entries[1].payload(), b"");
        assert_eq!(entries[1].payload_offset() as usize, bytes.len());
    }

    /// 断言 FLAT 源的分块迭代器为空。
    #[test]
    fn flat_sources_have_an_empty_chunk_iterator() {
        let mut bytes = vec![0; crate::FLAT_HEADER_LEN + 1];
        bytes[..4].copy_from_slice(b"MIRX");
        bytes[4] = crate::VERSION_MAJOR;
        bytes[5] = crate::VERSION_MINOR;
        bytes[6] = crate::Layout::Flat.to_u8();
        bytes[8] = crate::ColorFormat::A8.to_u8();
        bytes[12..16].copy_from_slice(&1u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&1u32.to_le_bytes());
        let checksum = crc32(&bytes[..24]);
        bytes[24..28].copy_from_slice(&checksum.to_le_bytes());
        let reader = Reader::open(&bytes).unwrap();
        assert_eq!(reader.chunks().len(), 0);
    }
}
