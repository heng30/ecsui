use core::ops::Range;

use super::{
    MEDIA_CRC_LEN, MEDIA_HEADER_LEN, MEDIA_SECTION_LEN, MEDIA_VERSION, MediaFlags, MediaHeader,
    MediaPayloadError, MediaSectionDescriptor,
};

/// 分节负载的头部与已校验的目录几何信息。
///
/// 解析只检查固定头部和传入的负载长度，不校验元数据校验和、完整性表或区段内容。负载长度必须来自所在资源，而不是当前读取窗口。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaLayout {
    header: MediaHeader,
    directory_end: u32,
    covered_len: u32,
}

impl MediaLayout {
    /// 准备对整个 DATA 的校验和扫描；当该负载使用索引完整性时返回 `None`。元数据和带类型的内容需要单独校验。
    pub fn whole_data(self) -> Option<super::WholeDataScan> {
        super::WholeDataScan::new(self)
    }

    /// 通过有界元数据读取校验完整性表的关联与 DATA 分区的精确覆盖范围。此操作不计算元数据或 DATA 字节的校验和。
    pub fn integrity(self) -> Result<super::integrity::MediaIntegrityScan, MediaPayloadError> {
        super::integrity::MediaIntegrityScan::new(self)
    }
    /// 返回负载的完整编码长度，按是否使用索引完整性决定是否计入校验和尾部。
    ///
    /// # 返回值
    /// 覆盖区长度，若未使用索引完整性则再加上 `MEDIA_CRC_LEN` 字节的校验和尾部。
    pub(super) fn payload_len(self) -> usize {
        self.covered_len as usize
            + if self.header.flags.has_indexed_integrity() {
                0
            } else {
                MEDIA_CRC_LEN
            }
    }

    /// 准备有界元数据校验和扫描。返回的区间可能再次访问目录；数据源必须支持这些读取而无需缓冲整个负载。
    pub fn metadata(self) -> super::MetadataScan {
        super::MetadataScan::new(self)
    }
    /// 从头部字节和负载总长度解析布局，并校验版本、长度与区段目录边界。
    ///
    /// # 参数
    /// - `header`: 负载起始处的头部字节，至少需要 `MEDIA_HEADER_LEN` 字节。
    /// - `payload_len`: 包含校验和尾部或索引完整性区的整个负载长度。
    ///
    /// # 返回值
    /// 解析成功时返回已检查头部与目录范围的布局。
    ///
    /// # 错误
    /// 版本不受支持、头部或负载被截断、长度溢出、区段目录越界时返回 `MediaPayloadError`。
    pub fn parse(header: &[u8], payload_len: usize) -> Result<Self, MediaPayloadError> {
        if let Some(&version) = header.first()
            && version != MEDIA_VERSION
        {
            return Err(MediaPayloadError::UnsupportedVersion(version));
        }
        let trailer_len = if header
            .get(1)
            .is_some_and(|&flags| MediaFlags::from_bits_retain(flags).has_indexed_integrity())
        {
            0
        } else {
            MEDIA_CRC_LEN
        };
        let needed = MEDIA_HEADER_LEN + trailer_len;
        if payload_len < needed {
            return Err(MediaPayloadError::Truncated {
                needed,
                available: payload_len,
            });
        }
        if header.len() < MEDIA_HEADER_LEN {
            return Err(MediaPayloadError::Truncated {
                needed: MEDIA_HEADER_LEN,
                available: header.len(),
            });
        }
        u32::try_from(payload_len).map_err(|_| MediaPayloadError::SizeOverflow)?;
        let header = MediaHeader::read(header);
        let directory_end = usize::from(header.section_count)
            .checked_mul(MEDIA_SECTION_LEN)
            .and_then(|len| MEDIA_HEADER_LEN.checked_add(len))
            .ok_or(MediaPayloadError::SizeOverflow)?;
        let covered_len = payload_len - trailer_len;
        if directory_end > covered_len {
            return Err(MediaPayloadError::SectionTableOutOfBounds);
        }
        Ok(Self {
            header,
            directory_end: directory_end as u32,
            covered_len: covered_len as u32,
        })
    }

    /// 返回解析得到的负载头部。
    pub const fn header(self) -> MediaHeader {
        self.header
    }
    /// 返回区段目录表在负载中的字节范围。
    pub fn directory_range(self) -> Range<usize> {
        MEDIA_HEADER_LEN..self.directory_end as usize
    }
    /// 返回整个 DATA 校验和尾部的位置；使用索引完整性时返回 `None`。
    pub fn checksum_trailer(self) -> Option<Range<usize>> {
        (!self.header.flags.has_indexed_integrity())
            .then_some(self.covered_len as usize..self.covered_len as usize + MEDIA_CRC_LEN)
    }
    /// 创建从头开始遍历区段目录记录的扫描器。
    pub fn sections(self) -> SectionScan {
        SectionScan {
            layout: self,
            next: 0,
            previous: None,
        }
    }
}

/// 使用常量存储按顺序校验独立的区段记录。
///
/// 只有所有结构检查都成功后才接受记录并前进。记录按目录顺序读取；跳过记录不能构成有效的扫描。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SectionScan {
    layout: MediaLayout,
    next: u16,
    previous: Option<MediaSectionDescriptor>,
}

impl SectionScan {
    /// 返回扫描器所属的负载布局。
    pub(super) const fn layout(&self) -> MediaLayout {
        self.layout
    }
    /// 返回下一条待读取区段记录在负载中的字节范围；记录已全部读取时返回 `None`。
    pub fn record_range(&self) -> Option<Range<usize>> {
        if self.next >= self.layout.header.section_count {
            return None;
        }
        let start = MEDIA_HEADER_LEN + usize::from(self.next) * MEDIA_SECTION_LEN;
        Some(start..start + MEDIA_SECTION_LEN)
    }

    /// 消费下一条完整的记录窗口。`Ok(None)` 表示所有声明的记录都已被接受；窗口过短是错误，而不是表结束。
    pub fn accept(
        &mut self,
        record: &[u8],
    ) -> Result<Option<MediaSectionDescriptor>, MediaPayloadError> {
        let Some(range) = self.record_range() else {
            return Ok(None);
        };
        if record.len() < MEDIA_SECTION_LEN {
            return Err(MediaPayloadError::Truncated {
                needed: range.end,
                available: range.start + record.len(),
            });
        }
        let index = self.next;
        let descriptor = MediaSectionDescriptor::read(record)
            .ok_or(MediaPayloadError::InvalidSectionKind { index })?;
        if descriptor.offset < self.layout.directory_end {
            return Err(MediaPayloadError::SectionBeforeBodies {
                index,
                offset: descriptor.offset,
                minimum: self.layout.directory_end,
            });
        }
        let end = descriptor
            .offset
            .checked_add(descriptor.size)
            .ok_or(MediaPayloadError::SizeOverflow)?;
        if end > self.layout.covered_len {
            return Err(MediaPayloadError::SectionOutOfBounds {
                index,
                offset: descriptor.offset,
                size: descriptor.size,
            });
        }
        if let Some(previous) = self.previous {
            if descriptor.offset < previous.offset {
                return Err(MediaPayloadError::SectionsOutOfOrder {
                    previous: index - 1,
                    next: index,
                });
            }
            if descriptor.offset < previous.offset + previous.size {
                return Err(MediaPayloadError::SectionsOverlap {
                    previous: index - 1,
                    next: index,
                });
            }
        }
        self.previous = Some(descriptor);
        self.next += 1;
        Ok(Some(descriptor))
    }
}
