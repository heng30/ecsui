use core::ops::Range;

use super::{
    MEDIA_HEADER_LEN, MEDIA_SECTION_LEN, MEDIA_VERSION, MediaLayout, MediaPayloadError,
    MediaSectionDescriptor, MediaSectionKind, SectionScan,
};
use crate::crc32::Crc32;

pub(super) struct MetadataCoverage {
    start: usize,
    len: usize,
}

impl MetadataCoverage {
    /// 从头部之后开始，创建一个覆盖给定负载总长度的元数据区间跟踪器。
    pub(super) fn new(len: usize) -> Self {
        Self {
            start: MEDIA_HEADER_LEN,
            len,
        }
    }
    /// 返回当前元数据起点到 DATA 区段起点之间的范围，并将起点推进到该区段之后。
    pub(super) fn before_data(&mut self, descriptor: MediaSectionDescriptor) -> Range<usize> {
        let start = self.start;
        let end = descriptor.offset() as usize;
        self.start = end + descriptor.size() as usize;
        start..end
    }
    /// 返回最后一个 DATA 区段之后到负载末尾的剩余范围。
    pub(super) fn tail(&self) -> Range<usize> {
        self.start..self.len
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Directory,
    LocateData,
    Bytes {
        start: usize,
        end: usize,
        terminal: bool,
    },
    Done,
}

/// 使用数据源窗口对元数据校验和覆盖范围做常量存储校验。
///
/// 读取 [`Self::read_range`] 返回的范围，并将任意非空前缀传给 [`Self::accept`]。不会保留输入字节的借用。目录记录会被访问两次，因此读取可能向后回退。DATA 字节被排除；其余所有覆盖字节（包括填充和整个 DATA 校验和尾部）都纳入校验。完成此扫描不会校验 DATA 或带类型负载的语义。
pub struct MetadataScan {
    scan: SectionScan,
    coverage: MetadataCoverage,
    crc: Crc32,
    record: [u8; MEDIA_SECTION_LEN],
    filled: usize,
    phase: Phase,
}

impl MetadataScan {
    /// 初始化元数据校验和扫描状态，先覆盖头部字段和目录区域。
    pub(super) fn new(layout: MediaLayout) -> Self {
        let header = layout.header();
        let count = header.section_count().to_le_bytes();
        let mut crc = Crc32::new();
        crc.update(&[MEDIA_VERSION, header.flags().bits(), count[0], count[1]]);
        let mut coverage = MetadataCoverage::new(layout.payload_len());
        coverage.start = layout.directory_range().end;
        let mut state = Self {
            scan: layout.sections(),
            coverage,
            crc,
            record: [0; MEDIA_SECTION_LEN],
            filled: 0,
            phase: Phase::Directory,
        };
        if state.scan.record_range().is_none() {
            state.locate_or_tail();
        }
        state
    }

    /// 返回当前需要从数据源读取的字节范围；扫描完成时返回 `None`。
    pub fn read_range(&self) -> Option<Range<usize>> {
        match self.phase {
            Phase::Directory | Phase::LocateData => {
                let range = self.scan.record_range()?;
                Some(range.start + self.filled..range.end)
            }
            Phase::Bytes { start, end, .. } => Some(start..end),
            Phase::Done => None,
        }
    }

    /// 接受当前请求范围的一个前缀。空输入、超出范围或扫描完成后的输入会被拒绝且不改变状态。每次调用执行的工作量以传入字节数为界。
    pub fn accept(&mut self, bytes: &[u8]) -> Result<(), MediaPayloadError> {
        let range = self
            .read_range()
            .ok_or(MediaPayloadError::InvalidDataRange)?;
        if bytes.is_empty() || bytes.len() > range.len() {
            return Err(MediaPayloadError::InvalidDataRange);
        }
        match self.phase {
            Phase::Directory | Phase::LocateData => {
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
                match self.phase {
                    Phase::Directory => {
                        self.crc.update(&record);
                        if self.scan.record_range().is_none() {
                            self.scan = self.scan.layout().sections();
                            self.locate_or_tail();
                        }
                    }
                    Phase::LocateData => {
                        if descriptor.kind() == MediaSectionKind::DATA {
                            let range = self.coverage.before_data(descriptor);
                            self.body(range, false);
                        } else {
                            self.locate_or_tail();
                        }
                    }
                    _ => unreachable!(),
                }
            }
            Phase::Bytes {
                start,
                end,
                terminal,
            } => {
                self.crc.update(bytes);
                let start = start + bytes.len();
                if start == end {
                    if terminal {
                        self.phase = Phase::Done;
                    } else {
                        self.locate_or_tail();
                    }
                } else {
                    self.phase = Phase::Bytes {
                        start,
                        end,
                        terminal,
                    };
                }
            }
            Phase::Done => unreachable!(),
        }
        Ok(())
    }

    /// 拒绝不完整的覆盖范围或不匹配的校验和。此调用不读取数据源。
    pub fn finish(self) -> Result<(), MediaPayloadError> {
        if !matches!(self.phase, Phase::Done) {
            return Err(MediaPayloadError::InvalidDataRange);
        }
        let expected = self.scan.layout().header().metadata_crc32;
        let actual = self.crc.finish();
        if actual != expected {
            return Err(MediaPayloadError::MetadataCrcMismatch { expected, actual });
        }
        Ok(())
    }

    /// 转入读取给定字节范围的阶段；范围为空时直接结束或继续定位 DATA 区段。
    fn body(&mut self, range: Range<usize>, terminal: bool) {
        if range.is_empty() {
            if terminal {
                self.phase = Phase::Done;
            } else {
                self.locate_or_tail();
            }
        } else {
            self.phase = Phase::Bytes {
                start: range.start,
                end: range.end,
                terminal,
            };
        }
    }

    /// 若还有目录记录则继续定位 DATA 区段，否则转入读取尾部覆盖范围。
    fn locate_or_tail(&mut self) {
        if self.scan.record_range().is_some() {
            self.phase = Phase::LocateData;
        } else {
            self.body(self.coverage.tail(), true);
        }
    }
}
