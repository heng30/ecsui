use core::ops::Range;

use super::IntegrityRanges;
use crate::media::{MediaPayload, MediaPayloadError, MediaSectionKind};

/// 仅基于元数据的 DATA 校验计划，带精确的校验和字节计数。
///
/// 规划不确立 DATA 完整性。只有 `verify` 会扫描采样或编码字节；
/// 两者都不分配内存，也不执行流式 I/O。
#[derive(Clone, Debug)]
pub struct DataCheckPlan<'a> {
    media: MediaPayload<'a>,
    coverage: Coverage<'a>,
    byte_len: u32,
}

#[derive(Clone, Debug)]
enum Coverage<'a> {
    Empty,
    Whole,
    Indexed(IntegrityRanges<'a>),
}

impl<'a> MediaPayload<'a> {
    /// 为负载相对的 DATA 请求规划实际校验和覆盖范围。
    ///
    /// 请求必须位于单个 DATA 区段内。整段 DATA 完整性对任何非空请求计入全部 DATA 体。
    /// 索引式完整性只选择相交分区。空请求不校验任何 DATA 字节。
    /// 规划扫描区段元数据并使用有界索引查找，不读取 DATA。
    pub fn data_check_plan(
        self,
        requested: Range<u32>,
    ) -> Result<DataCheckPlan<'a>, MediaPayloadError> {
        if requested.start > requested.end
            || !self
                .sections_of_kind(MediaSectionKind::DATA)
                .any(|section| {
                    let descriptor = section.descriptor();
                    requested.start >= descriptor.offset()
                        && requested.end <= descriptor.offset() + descriptor.size()
                })
        {
            return Err(MediaPayloadError::InvalidDataRange);
        }
        let (coverage, byte_len) = if requested.is_empty() {
            (Coverage::Empty, 0)
        } else if let Some(table) = self.integrity() {
            let ranges = table.intersecting(requested);
            let first = ranges.clone().next().expect("validated DATA coverage");
            let last = ranges.clone().next_back().expect("validated DATA coverage");
            // 单个 DATA 区段内的分区没有间隙也没有重叠。
            let byte_len = last.range().end - first.offset();
            (Coverage::Indexed(ranges), byte_len)
        } else {
            let byte_len = self
                .sections_of_kind(MediaSectionKind::DATA)
                .map(|section| section.descriptor().size())
                .sum();
            (Coverage::Whole, byte_len)
        };
        Ok(DataCheckPlan {
            media: self,
            coverage,
            byte_len,
        })
    }
}

impl DataCheckPlan<'_> {
    /// 返回索引覆盖范围的最后结束偏移；其他覆盖模式返回 `None`。
    pub(crate) fn covered_end(&self) -> Option<u32> {
        match &self.coverage {
            Coverage::Indexed(ranges) => ranges.clone().next_back().map(|range| range.range().end),
            Coverage::Empty | Coverage::Whole => None,
        }
    }

    /// `verify` 实际扫描的 DATA 字节数，不包含已读取的元数据。
    pub const fn byte_len(&self) -> u32 {
        self.byte_len
    }

    /// 校验计划指定的不可变字节；构建计划本身不是校验。
    pub fn verify(self) -> Result<(), MediaPayloadError> {
        match self.coverage {
            Coverage::Empty => Ok(()),
            Coverage::Whole => self.media.validate_data(),
            Coverage::Indexed(ranges) => {
                for range in ranges {
                    self.media.validate_integrity_range(range)?;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests;
