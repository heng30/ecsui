use core::ops::Range;

use super::entry::{ChunkTableMeta, EntryRecord};
use super::{ContainerHeader, FlatImageLayout, ReadError, ReadOptions};
use crate::header::{CHUNK_FILE_HEADER_LEN, CHUNK_TABLE_ENTRY_LEN, FLAT_HEADER_LEN, Layout};
use crate::{ChunkFlags, ChunkType};

/// 从头部解析出的容器几何信息，与源存储无关。
///
/// 它是按范围读取的基础件，不代替 [`super::Reader::open`]。它只校验头部与目录范围，不校验源字节是否存在、未读记录或负载语义。消费方在发布资源前必须自行检查这些。它不保留输入切片，解析也不分配内存。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContainerLayout {
    pub(super) header: ContainerHeader,
    logical_len: usize,
    pub(super) table: Option<ChunkTableMeta>,
}

impl ContainerLayout {
    /// 根据公共八字节前缀确定完整头部长度。
    pub fn header_len(prefix: &[u8]) -> Result<usize, ReadError> {
        Ok(match super::parse_file_header(prefix)?.layout {
            Layout::Flat => FLAT_HEADER_LEN,
            Layout::Chunk => CHUNK_FILE_HEADER_LEN,
        })
    }

    /// 解析一个完整的头部窗口。尾部多余字节的规则在检查完整源时适用，不适用于此窗口。
    pub fn parse(header: &[u8], options: &ReadOptions) -> Result<Self, ReadError> {
        Self::inspect(header, None, options).map(|(layout, _)| layout)
    }

    /// 解析头部并校验可选源长度与分块目录元数据。
    ///
    /// # 参数
    /// - `bytes`: 包含完整头部窗口的字节切片。
    /// - `available`: 源总长度下界；`Some` 时若小于逻辑长度则返回 `Truncated`。
    /// - `options`: 读取选项，提供最大分块数。
    ///
    /// # 返回值
    /// 成功时返回容器布局，以及 FLAT 布局时附带的 `FlatImageLayout`。
    ///
    /// # 错误
    /// 头部、目录、长度或分块数不合规时返回对应的 `ReadError`。
    pub(super) fn inspect(
        bytes: &[u8],
        available: Option<usize>,
        options: &ReadOptions,
    ) -> Result<(Self, Option<FlatImageLayout>), ReadError> {
        let file = super::parse_file_header(bytes)?;
        let (header, logical_len, flat) = match file.layout {
            Layout::Flat => {
                let header = super::parse_flat_header(bytes, file)?;
                let flat = FlatImageLayout::from_header(header)?;
                (
                    ContainerHeader::Flat(header),
                    flat.logical_len(),
                    Some(flat),
                )
            }
            Layout::Chunk => {
                let header = super::parse_chunk_header(bytes, file)?;
                let len = super::chunk_logical_len(header, available.unwrap_or(usize::MAX))?;
                (ContainerHeader::Chunk(header), len, None)
            }
        };
        if let Some(available) = available
            && available < logical_len
        {
            return Err(ReadError::Truncated {
                needed: logical_len,
                available,
            });
        }
        let table = match header {
            ContainerHeader::Flat(_) => None,
            ContainerHeader::Chunk(header) => {
                Some(ChunkTableMeta::from_header(header, options.max_chunks())?)
            }
        };
        Ok((
            Self {
                header,
                logical_len,
                table,
            },
            flat,
        ))
    }

    /// 返回文件布局（FLAT 或 CHUNK）。
    pub const fn layout(self) -> Layout {
        self.header.file().layout
    }
    /// 返回头部声明的主类型。需在目录中查找首个匹配条目；该提示不校验负载，也不保证条目存在。
    pub fn primary_type(self) -> Option<ChunkType> {
        self.header.primary_type()
    }
    /// 返回声明的逻辑文件长度（字节）。
    pub const fn logical_len(self) -> usize {
        self.logical_len
    }
    /// 返回分块目录中的记录数量；FLAT 布局返回 0。
    pub const fn chunk_count(self) -> usize {
        match self.header {
            ContainerHeader::Flat(_) => 0,
            ContainerHeader::Chunk(header) => header.chunk_count as usize,
        }
    }

    /// 返回 FLAT 布局的图像几何信息；CHUNK 布局返回 `None`。
    ///
    /// # Panic
    /// 若头部为 FLAT 但几何未通过解析阶段校验，`expect` 会 panic（正常解析路径不会触发）。
    pub fn flat_image(self) -> Option<FlatImageLayout> {
        match self.header {
            ContainerHeader::Flat(header) => {
                Some(FlatImageLayout::from_header(header).expect("validated FLAT geometry"))
            }
            ContainerHeader::Chunk(_) => None,
        }
    }

    /// 返回文件相对的记录窗口；索引不存在或越界时返回 `None`。
    pub fn chunk_record_range(self, index: usize) -> Option<Range<usize>> {
        let start = self.table?.record_offset(index).ok()?;
        Some(start..start + CHUNK_TABLE_ENTRY_LEN)
    }

    /// 用逻辑文件边界校验一条孤立记录，不读取其负载。记录切片从 [`Self::chunk_record_range`] 返回的范围开始。
    pub fn chunk(self, index: usize, record: &[u8]) -> Result<Option<ChunkLocation>, ReadError> {
        let (Some(table), ContainerHeader::Chunk(header)) = (self.table, self.header) else {
            return Ok(None);
        };
        if index >= self.chunk_count() {
            return Ok(None);
        }
        let record = table.validate_record(record, index, header.file_size)?;
        Ok(Some(ChunkLocation { index, record }))
    }
}

/// 一条已校验的目录记录，不包含借用或已解码的负载。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkLocation {
    index: usize,
    record: EntryRecord,
}

impl ChunkLocation {
    /// 返回该分块记录在目录中的索引。
    pub const fn index(self) -> usize {
        self.index
    }
    /// 返回分块类型。
    pub const fn chunk_type(self) -> ChunkType {
        self.record.chunk_type
    }
    /// 返回分块标志位。
    pub const fn flags(self) -> ChunkFlags {
        self.record.flags
    }
    /// 返回负载在文件中的字节范围。
    pub fn payload_range(self) -> Range<usize> {
        let start = self.record.payload_offset as usize;
        start..start + self.record.payload_size as usize
    }
}
