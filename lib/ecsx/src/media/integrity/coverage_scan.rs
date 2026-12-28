use core::ops::Range;

use super::{IntegrityError, IntegrityScan, advance_coverage, check_table};
use crate::media::{
    MEDIA_SECTION_LEN, MediaLayout, MediaPayloadError, MediaSectionDescriptor, MediaSectionKind,
    SectionScan,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Discover,
    Sections,
    Records,
    Done,
}

/// 在不读取 DATA 字节的情况下校验表关联与精确的 DATA 分区覆盖。
///
/// 读取 `read_range()` 的非空前缀并传给 `accept`。范围相对负载，且会重访目录记录。
/// 源必须提供同一个不可变版本。成功完成并不确立元数据或 DATA 校验和有效；这些检查保持独立。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaIntegrityScan {
    sections: SectionScan,
    table: Option<MediaSectionDescriptor>,
    duplicate: bool,
    records: Option<IntegrityScan>,
    cursor: u32,
    end: u32,
    record: [u8; MEDIA_SECTION_LEN],
    filled: usize,
    phase: Phase,
}

impl MediaIntegrityScan {
    /// 为给定布局创建完整性扫描器。
    pub(crate) fn new(layout: MediaLayout) -> Result<Self, MediaPayloadError> {
        let mut scan = Self {
            sections: layout.sections(),
            table: None,
            duplicate: false,
            records: None,
            cursor: 0,
            end: 0,
            record: [0; MEDIA_SECTION_LEN],
            filled: 0,
            phase: Phase::Discover,
        };
        if scan.sections.record_range().is_none() {
            scan.discovered()?;
        }
        Ok(scan)
    }

    /// 返回下一段待提供的负载相对字节范围；完成时返回 `None`。
    pub fn read_range(&self) -> Option<Range<usize>> {
        let mut range = match self.phase {
            Phase::Discover | Phase::Sections => self.sections.record_range()?,
            Phase::Records => {
                let range = self.records.as_ref()?.record_range()?;
                let base = self.table?.offset() as usize;
                base + range.start..base + range.end
            }
            Phase::Done => return None,
        };
        range.start += self.filled;
        Some(range)
    }

    /// 无效窗口与被拒绝的记录不改变扫描状态。未完成的记录保留在固定存储中，直到剩余字节到达。
    pub fn accept(&mut self, bytes: &[u8]) -> Result<(), MediaPayloadError> {
        let range = self
            .read_range()
            .ok_or(MediaPayloadError::InvalidDataRange)?;
        if bytes.is_empty() || bytes.len() > range.len() {
            return Err(MediaPayloadError::InvalidDataRange);
        }
        let mut next = *self;
        next.record[next.filled..next.filled + bytes.len()].copy_from_slice(bytes);
        next.filled += bytes.len();
        if next.filled == MEDIA_SECTION_LEN {
            next.complete_record()?;
            next.filled = 0;
        }
        *self = next;
        Ok(())
    }

    /// 返回已校验的 INTEGRITY 描述符；整段 DATA 完整性返回 `None`。拒绝未完成的扫描。
    pub fn finish(self) -> Result<Option<MediaSectionDescriptor>, MediaPayloadError> {
        if self.phase != Phase::Done {
            return Err(MediaPayloadError::InvalidDataRange);
        }
        Ok(self.table)
    }

    /// 完成累积记录并按当前阶段推进状态机。
    fn complete_record(&mut self) -> Result<(), MediaPayloadError> {
        match self.phase {
            Phase::Discover | Phase::Sections => {
                let section = self
                    .sections
                    .accept(&self.record)?
                    .expect("requested section record");
                if self.phase == Phase::Discover {
                    if section.kind() == MediaSectionKind::INTEGRITY {
                        self.duplicate |= self.table.is_some();
                        self.table.get_or_insert(section);
                    }
                    if self.sections.record_range().is_none() {
                        self.discovered()?;
                    }
                } else if section.kind() == MediaSectionKind::DATA && section.size() != 0 {
                    self.cursor = section.offset();
                    self.end = self.cursor + section.size();
                    self.next_partition()?;
                } else {
                    self.next_section();
                }
            }
            Phase::Records => {
                let range = self
                    .records
                    .as_mut()
                    .unwrap()
                    .accept(&self.record)
                    .map_err(MediaPayloadError::Integrity)?
                    .expect("requested integrity record");
                self.cursor = advance_coverage(self.cursor, self.end, range)
                    .map_err(MediaPayloadError::Integrity)?;
                if self.cursor == self.end {
                    self.next_section();
                } else {
                    self.next_partition()?;
                }
            }
            Phase::Done => unreachable!(),
        }
        Ok(())
    }

    /// 目录读取结束后校验完整性表关联并进入记录扫描阶段。
    fn discovered(&mut self) -> Result<(), MediaPayloadError> {
        let layout = self.sections.layout();
        check_table(
            layout.header().flags().has_indexed_integrity(),
            self.table,
            self.duplicate,
        )?;
        if let Some(table) = self.table {
            self.records = Some(
                IntegrityScan::new(table.size() as usize).map_err(MediaPayloadError::Integrity)?,
            );
            self.sections = layout.sections();
            self.next_section();
        } else {
            self.phase = Phase::Done;
        }
        Ok(())
    }

    /// 进入下一个完整性分区记录，缺少记录时报告覆盖不完整。
    fn next_partition(&mut self) -> Result<(), MediaPayloadError> {
        if self.records.as_ref().unwrap().record_range().is_none() {
            return Err(MediaPayloadError::Integrity(
                IntegrityError::IncompleteCoverage {
                    offset: self.cursor,
                },
            ));
        }
        self.phase = Phase::Records;
        Ok(())
    }

    /// 查找下一个非空 DATA 区段，否则结束或报告多余记录。
    fn next_section(&mut self) {
        if self.sections.record_range().is_some() {
            self.phase = Phase::Sections;
        } else if self.records.as_ref().unwrap().record_range().is_some() {
            // 任何剩余的非空范围都位于声明的 DATA 覆盖之外。
            self.cursor = self.end;
            self.phase = Phase::Records;
        } else {
            self.phase = Phase::Done;
        }
    }
}
