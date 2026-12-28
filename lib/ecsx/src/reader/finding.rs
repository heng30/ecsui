use core::iter::FusedIterator;

use super::{ChunkRef, ContainerHeader, EntryIter, Reader};
use crate::{ChunkType, PrimaryHints};

/// 表示 MIRX 容器的非致命合规问题。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ComplianceFinding {
    /// 未选择 primary 类型，但 primary 提示仍未清零。
    StalePrimaryHints { hints: PrimaryHints },
    /// 选定的 primary 类型在分块表中没有对应条目。
    StalePrimaryType {
        chunk_type: ChunkType,
        hints: PrimaryHints,
    },
    /// 匹配的 primary 使用了旧版全零提示表示。
    LegacyZeroPrimaryHints { index: u16, chunk_type: ChunkType },
    /// 源文件中有两个非空负载范围相互重叠。
    OverlappingPayloads {
        first_index: u16,
        second_index: u16,
        overlap_offset: u32,
        overlap_size: u32,
    },
}

#[derive(Clone, Copy, Debug)]
enum PrimaryCheck {
    Skip,
    Inspect {
        chunk_type: Option<ChunkType>,
        hints: PrimaryHints,
    },
}

/// 惰性、零分配地遍历非致命容器发现项的迭代器。
#[derive(Clone, Debug)]
pub struct FindingIter<'a> {
    primary_pending: bool,
    primary_check: PrimaryCheck,
    primary_entries: EntryIter<'a>,
    overlap_outer: EntryIter<'a>,
    overlap_inner: EntryIter<'a>,
    overlap_first: Option<ChunkRef<'a>>,
}

impl<'a> FindingIter<'a> {
    /// 基于条目迭代器与 primary 检查配置构造发现项迭代器。
    ///
    /// # 参数
    /// - `entries`: 分块条目迭代器，用于复用各项遍历状态
    /// - `primary_check`: primary 检查配置
    ///
    /// # 返回值
    /// 待产出的发现项迭代器。
    fn new(entries: EntryIter<'a>, primary_check: PrimaryCheck) -> Self {
        let primary_entries = entries.clone();
        let mut overlap_outer = entries;
        let overlap_first = overlap_outer.next();
        let overlap_inner = overlap_outer.clone();
        Self {
            primary_pending: true,
            primary_check,
            primary_entries,
            overlap_outer,
            overlap_inner,
            overlap_first,
        }
    }

    /// 返回下一个 primary 相关的发现项。
    ///
    /// # 返回值
    /// primary 提示或类型存在问题时返回对应发现项；跳过、已处理或合法时返回 `None`。
    fn next_primary(&mut self) -> Option<ComplianceFinding> {
        if !self.primary_pending {
            return None;
        }
        self.primary_pending = false;

        let PrimaryCheck::Inspect { chunk_type, hints } = self.primary_check else {
            return None;
        };
        let Some(chunk_type) = chunk_type else {
            return (!hints.is_zero()).then_some(ComplianceFinding::StalePrimaryHints { hints });
        };

        match self
            .primary_entries
            .find(|entry| entry.chunk_type() == chunk_type)
        {
            None => Some(ComplianceFinding::StalePrimaryType { chunk_type, hints }),
            Some(entry) if hints.is_zero() => Some(ComplianceFinding::LegacyZeroPrimaryHints {
                index: u16::try_from(entry.index()).expect("validated MIRX chunk count"),
                chunk_type,
            }),
            Some(_) => None,
        }
    }

    /// 按条目表顺序返回下一个非空负载重叠发现项。
    ///
    /// # 返回值
    /// 存在重叠时返回 `OverlappingPayloads`，否则返回 `None`。
    fn next_overlap(&mut self) -> Option<ComplianceFinding> {
        loop {
            let first = self.overlap_first?;
            for second in self.overlap_inner.by_ref() {
                if let Some((overlap_offset, overlap_size)) = payload_overlap(first, second) {
                    return Some(ComplianceFinding::OverlappingPayloads {
                        first_index: u16::try_from(first.index())
                            .expect("validated MIRX chunk count"),
                        second_index: u16::try_from(second.index())
                            .expect("validated MIRX chunk count"),
                        overlap_offset,
                        overlap_size,
                    });
                }
            }

            self.overlap_first = self.overlap_outer.next();
            self.overlap_inner = self.overlap_outer.clone();
        }
    }
}

impl<'a> Iterator for FindingIter<'a> {
    type Item = ComplianceFinding;

    /// 先产出 primary 发现项，再逐个产出负载重叠发现项。
    fn next(&mut self) -> Option<Self::Item> {
        self.next_primary().or_else(|| self.next_overlap())
    }
}

impl FusedIterator for FindingIter<'_> {}

impl<'a> Reader<'a> {
    /// 以流式、零分配方式产出非致命容器合规问题。
    pub fn compliance_findings(&self) -> FindingIter<'a> {
        let primary_check = match self.header {
            ContainerHeader::Chunk(header) => PrimaryCheck::Inspect {
                chunk_type: ChunkType::new(header.primary_chunk_type),
                hints: self.primary_hints(),
            },
            ContainerHeader::Flat(_) => PrimaryCheck::Skip,
        };
        FindingIter::new(self.chunks(), primary_check)
    }
}

/// 计算两个分块负载范围的交集偏移与大小。
///
/// # 参数
/// - `first`: 第一个分块引用
/// - `second`: 第二个分块引用
///
/// # 返回值
/// 两个负载范围重叠时返回 `(偏移, 大小)`；空负载或无重叠时返回 `None`。
///
/// # Panic
/// 当已验证的负载大小或范围无法用 `u32` 表示或相加溢出时 panic。
fn payload_overlap(first: ChunkRef<'_>, second: ChunkRef<'_>) -> Option<(u32, u32)> {
    let first_size = u32::try_from(first.payload().len()).expect("validated MIRX payload size");
    let second_size = u32::try_from(second.payload().len()).expect("validated MIRX payload size");
    if first_size == 0 || second_size == 0 {
        return None;
    }

    let first_end = first
        .payload_offset()
        .checked_add(first_size)
        .expect("validated MIRX payload range");
    let second_end = second
        .payload_offset()
        .checked_add(second_size)
        .expect("validated MIRX payload range");
    let overlap_offset = first.payload_offset().max(second.payload_offset());
    let overlap_end = first_end.min(second_end);
    if overlap_offset < overlap_end {
        Some((overlap_offset, overlap_end - overlap_offset))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;
    use crate::header::{CHUNK_FILE_HEADER_LEN, CHUNK_TABLE_ENTRY_LEN, VERSION_MINOR, chunk_type};
    use crate::{ColorFormat, Layout, Reader, crc32, encode_chunks};

    /// 重新计算并写入分块头部前 40 字节的 CRC32 校验和。
    fn refresh_crc(bytes: &mut [u8]) {
        let checksum = crc32(&bytes[..40]);
        bytes[40..44].copy_from_slice(&checksum.to_le_bytes());
    }

    /// 写入 primary 类型与提示字段并刷新头部校验和。
    fn set_primary(bytes: &mut [u8], chunk_type: u16, hints: PrimaryHints) {
        bytes[20..22].copy_from_slice(&chunk_type.to_le_bytes());
        bytes[22..24].copy_from_slice(&hints.sample_layout().raw().to_le_bytes());
        bytes[24..28].copy_from_slice(&hints.width().to_le_bytes());
        bytes[28..32].copy_from_slice(&hints.height().to_le_bytes());
        bytes[32..36].copy_from_slice(&hints.stride().to_le_bytes());
        refresh_crc(bytes);
    }

    /// 将指定分块表条目的负载偏移与大小写入字节缓冲区。
    fn set_payload_range(bytes: &mut [u8], index: usize, offset: u32, size: u32) {
        let entry = CHUNK_FILE_HEADER_LEN + index * CHUNK_TABLE_ENTRY_LEN;
        bytes[entry + 4..entry + 8].copy_from_slice(&offset.to_le_bytes());
        bytes[entry + 8..entry + 12].copy_from_slice(&size.to_le_bytes());
    }

    /// 读取指定分块表条目的负载偏移。
    fn payload_offset(bytes: &[u8], index: usize) -> u32 {
        let entry = CHUNK_FILE_HEADER_LEN + index * CHUNK_TABLE_ENTRY_LEN;
        u32::from_le_bytes(bytes[entry + 4..entry + 8].try_into().unwrap())
    }

    /// 构造一个最小的 A8 格式 FLAT 图像字节缓冲区。
    fn flat_a8() -> alloc::vec::Vec<u8> {
        let mut bytes = vec![0; crate::FLAT_HEADER_LEN + 1];
        bytes[..4].copy_from_slice(b"MIRX");
        bytes[4] = crate::VERSION_MAJOR;
        bytes[5] = VERSION_MINOR;
        bytes[6] = Layout::Flat.to_u8();
        bytes[8] = ColorFormat::A8.to_u8();
        bytes[12..16].copy_from_slice(&1u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&1u32.to_le_bytes());
        let checksum = crc32(&bytes[..24]);
        bytes[24..28].copy_from_slice(&checksum.to_le_bytes());
        bytes
    }

    /// 验证干净的 FLAT 与无 primary 分块的文件不产生任何发现项。
    #[test]
    fn flat_and_clean_no_primary_chunk_have_no_findings() {
        assert_eq!(
            Reader::open(&flat_a8())
                .unwrap()
                .compliance_findings()
                .next(),
            None
        );

        let mut bytes = encode_chunks(&[(chunk_type::META, 0, b"meta")]);
        set_primary(&mut bytes, 0, PrimaryHints::ZERO);
        assert_eq!(
            Reader::open(&bytes).unwrap().compliance_findings().next(),
            None
        );
    }

    /// 验证能报告过期的 primary 提示与缺失对应条目的 primary 类型。
    #[test]
    fn reports_stale_hints_and_stale_primary_type() {
        let hints = PrimaryHints::new(crate::image::SampleLayout::new(0xa5), 3, 4, 12);
        let mut stale_hints = encode_chunks(&[]);
        set_primary(&mut stale_hints, 0, hints);
        assert_eq!(
            Reader::open(&stale_hints)
                .unwrap()
                .compliance_findings()
                .collect::<alloc::vec::Vec<_>>(),
            vec![ComplianceFinding::StalePrimaryHints { hints }]
        );

        let mut stale_type = encode_chunks(&[(chunk_type::META, 0, b"meta")]);
        set_primary(&mut stale_type, chunk_type::VECTOR, hints);
        assert_eq!(
            Reader::open(&stale_type)
                .unwrap()
                .compliance_findings()
                .collect::<alloc::vec::Vec<_>>(),
            vec![ComplianceFinding::StalePrimaryType {
                chunk_type: ChunkType::VECTOR,
                hints,
            }]
        );
    }

    /// 验证第一个匹配的 primary 使用全零提示时报告旧版格式问题。
    #[test]
    fn reports_legacy_zero_hints_for_the_first_matching_primary() {
        let mut bytes = encode_chunks(&[
            (chunk_type::META, 0, b"meta"),
            (chunk_type::FONT, 0, b"first"),
            (chunk_type::FONT, 0, b"second"),
        ]);
        set_primary(&mut bytes, chunk_type::FONT, PrimaryHints::ZERO);
        assert_eq!(
            Reader::open(&bytes).unwrap().compliance_findings().next(),
            Some(ComplianceFinding::LegacyZeroPrimaryHints {
                index: 1,
                chunk_type: ChunkType::FONT,
            })
        );

        set_primary(
            &mut bytes,
            chunk_type::FONT,
            PrimaryHints::new(crate::image::SampleLayout::NONE, 0, 0, 0),
        );
        assert_eq!(
            Reader::open(&bytes).unwrap().compliance_findings().next(),
            None
        );
    }

    /// 验证先报告 primary 问题，再按条目表顺序各报告一次非空负载重叠。
    #[test]
    fn reports_primary_then_each_non_empty_overlap_once_in_table_order() {
        let mut bytes = encode_chunks(&[
            (chunk_type::META, 0, b"abcdefgh"),
            (chunk_type::FONT, 0, b"ijklmnop"),
            (chunk_type::VECTOR, 0, b"qrstuvwx"),
        ]);
        let start = payload_offset(&bytes, 0);
        set_payload_range(&mut bytes, 1, start + 2, 5);
        set_payload_range(&mut bytes, 2, start + 4, 4);

        assert_eq!(
            Reader::open(&bytes)
                .unwrap()
                .compliance_findings()
                .collect::<alloc::vec::Vec<_>>(),
            vec![
                ComplianceFinding::LegacyZeroPrimaryHints {
                    index: 0,
                    chunk_type: ChunkType::META,
                },
                ComplianceFinding::OverlappingPayloads {
                    first_index: 0,
                    second_index: 1,
                    overlap_offset: start + 2,
                    overlap_size: 5,
                },
                ComplianceFinding::OverlappingPayloads {
                    first_index: 0,
                    second_index: 2,
                    overlap_offset: start + 4,
                    overlap_size: 4,
                },
                ComplianceFinding::OverlappingPayloads {
                    first_index: 1,
                    second_index: 2,
                    overlap_offset: start + 4,
                    overlap_size: 3,
                },
            ]
        );
    }

    /// 验证空负载与相邻负载范围不产生重叠发现项。
    #[test]
    fn ignores_empty_and_adjacent_payload_ranges() {
        let mut bytes = encode_chunks(&[
            (chunk_type::META, 0, b"abcd"),
            (chunk_type::FONT, 0, b"efgh"),
            (chunk_type::VECTOR, 0, b""),
        ]);
        set_primary(&mut bytes, 0, PrimaryHints::ZERO);
        let start = payload_offset(&bytes, 0);
        set_payload_range(&mut bytes, 1, start + 4, 4);
        set_payload_range(&mut bytes, 2, start + 1, 0);
        assert_eq!(
            Reader::open(&bytes).unwrap().compliance_findings().next(),
            None
        );
    }

    /// 验证迭代器克隆与融合后的遍历状态相互独立。
    #[test]
    fn iterator_clone_and_fused_state_are_independent() {
        let mut bytes = encode_chunks(&[(chunk_type::META, 0, b"abcd")]);
        set_primary(&mut bytes, chunk_type::META, PrimaryHints::ZERO);
        let reader = Reader::open(&bytes).unwrap();
        let mut findings = reader.compliance_findings();
        let mut clone = findings.clone();
        assert_eq!(findings.next(), clone.next());
        assert_eq!(findings.next(), None);
        assert_eq!(findings.next(), None);
        assert_eq!(clone.next(), None);
    }
}
