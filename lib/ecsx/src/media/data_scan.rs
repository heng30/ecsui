use core::ops::Range;

use super::{MEDIA_SECTION_LEN, MediaLayout, MediaPayloadError, MediaSectionKind, SectionScan};
use crate::crc32::Crc32;

#[derive(Clone, Copy)]
enum Phase {
    Directory,
    Data { start: usize, end: usize },
    Trailer,
    Done,
}

/// 通过源窗口在常数存储下校验整段 DATA 校验和。
///
/// 范围使用负载相对偏移，可能在 DATA 体与目录记录之间回退。需从同一不可变源提供每个请求范围的非空前缀。
/// 本扫描不校验元数据、填充或类型化负载语义；在消费 DATA 前必须单独校验元数据与完整性表关联。
pub struct WholeDataScan {
    scan: SectionScan,
    record: [u8; MEDIA_SECTION_LEN],
    filled: usize,
    phase: Phase,
    crc: Crc32,
    expected: u32,
}

impl WholeDataScan {
    /// 为给定布局创建扫描器；缺少校验和尾字段时返回 `None`。
    pub(super) fn new(layout: MediaLayout) -> Option<Self> {
        layout.checksum_trailer()?;
        let mut state = Self {
            scan: layout.sections(),
            record: [0; MEDIA_SECTION_LEN],
            filled: 0,
            phase: Phase::Directory,
            crc: Crc32::new(),
            expected: 0,
        };
        state.advance();
        Some(state)
    }

    /// 返回下一段待提供的负载相对字节范围；扫描完成时返回 `None`。
    pub fn read_range(&self) -> Option<Range<usize>> {
        match self.phase {
            Phase::Directory => {
                let range = self.scan.record_range()?;
                Some(range.start + self.filled..range.end)
            }
            Phase::Data { start, end } => Some(start..end),
            Phase::Trailer => {
                let range = self.scan.layout().checksum_trailer()?;
                Some(range.start + self.filled..range.end)
            }
            Phase::Done => None,
        }
    }

    /// 接受请求范围内的非空前缀；无效输入不改变当前位置与校验和。
    pub fn accept(&mut self, bytes: &[u8]) -> Result<(), MediaPayloadError> {
        let range = self
            .read_range()
            .ok_or(MediaPayloadError::InvalidDataRange)?;
        if bytes.is_empty() || bytes.len() > range.len() {
            return Err(MediaPayloadError::InvalidDataRange);
        }
        match self.phase {
            Phase::Directory => {
                let mut record = self.record;
                let filled = self.filled + bytes.len();
                record[self.filled..filled].copy_from_slice(bytes);
                if filled < MEDIA_SECTION_LEN {
                    self.record = record;
                    self.filled = filled;
                    return Ok(());
                }
                let descriptor = self
                    .scan
                    .accept(&record)?
                    .expect("pending directory record");
                self.filled = 0;
                if descriptor.kind() == MediaSectionKind::DATA && descriptor.size() != 0 {
                    let start = descriptor.offset() as usize;
                    self.phase = Phase::Data {
                        start,
                        end: start + descriptor.size() as usize,
                    };
                } else {
                    self.advance();
                }
            }
            Phase::Data { start, end } => {
                self.crc.update(bytes);
                let start = start + bytes.len();
                if start == end {
                    self.advance();
                } else {
                    self.phase = Phase::Data { start, end };
                }
            }
            Phase::Trailer => {
                let filled = self.filled + bytes.len();
                self.record[self.filled..filled].copy_from_slice(bytes);
                self.filled = filled;
                if bytes.len() == range.len() {
                    self.expected = u32::from_le_bytes(self.record[..4].try_into().unwrap());
                    self.phase = Phase::Done;
                }
            }
            Phase::Done => unreachable!(),
        }
        Ok(())
    }

    /// 拒绝未完成的扫描或校验和不匹配，不读取源数据。
    pub fn finish(self) -> Result<(), MediaPayloadError> {
        if !matches!(self.phase, Phase::Done) {
            return Err(MediaPayloadError::InvalidDataRange);
        }
        verify_checksum(self.expected, self.crc.finish())
    }

    /// 根据是否还有待读目录记录切换到下一阶段。
    fn advance(&mut self) {
        self.phase = if self.scan.record_range().is_some() {
            Phase::Directory
        } else {
            Phase::Trailer
        };
    }
}

/// 比较期望与实际校验和，不相等时返回 `DataCrcMismatch`。
pub(super) fn verify_checksum(expected: u32, actual: u32) -> Result<(), MediaPayloadError> {
    if actual != expected {
        return Err(MediaPayloadError::DataCrcMismatch { expected, actual });
    }
    Ok(())
}
