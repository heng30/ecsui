use crate::coding::CodingId;
use crate::wire::{read_u16_le, read_u32_le, write_u16_le, write_u32_le};

/// 编码表记录数字段的字节宽度。
pub const CODING_TABLE_HEADER_LEN: usize = 4;
/// 单条编码记录的字节宽度（标识符、修订号与参数结束位）。
pub const CODING_RECORD_LEN: usize = 8;

/// 单个编码配置及其借用的、配置专属参数。
///
/// 空参数表示采用该标识符与修订号的默认配置。
/// 可表示不代表解码器支持该配置。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodingRecord<'a> {
    id: CodingId,
    revision: u16,
    params: &'a [u8],
}

impl<'a> CodingRecord<'a> {
    /// 按选定平面顺序排列的紧凑逻辑采样，无编解码器参数。
    pub const RAW: Self = Self::new(CodingId::RAW, 1, &[]);

    /// 用编码标识符、修订号与借用参数构造记录。
    pub const fn new(id: CodingId, revision: u16, params: &'a [u8]) -> Self {
        Self {
            id,
            revision,
            params,
        }
    }

    /// 返回编码标识符。
    pub const fn id(self) -> CodingId {
        self.id
    }

    /// 返回编码修订号。
    pub const fn revision(self) -> u16 {
        self.revision
    }

    /// 返回配置专属参数字节切片。
    pub const fn params(self) -> &'a [u8] {
        self.params
    }

    /// 按给定参数结束位编码为 8 字节线格式记录。
    pub(crate) fn encode_entry(self, params_end: u32) -> [u8; CODING_RECORD_LEN] {
        let mut bytes = [0; CODING_RECORD_LEN];
        write_u16_le(&mut bytes, 0, self.id.raw());
        write_u16_le(&mut bytes, 2, self.revision);
        write_u32_le(&mut bytes, 4, params_end);
        bytes
    }
}

/// 对 CODINGS 区段进行已校验、零分配的按序号访问。
///
/// 该区段依次存储小端计数、定长记录与参数字节。每条记录保存累积参数结束位；
/// 相邻结束位界定借用参数，无需重复存储偏移与长度。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodingTable<'a> {
    records: &'a [u8],
    params: &'a [u8],
}

impl<'a> CodingTable<'a> {
    /// 解析并校验 CODINGS 区段字节，失败时返回对应错误。
    pub(crate) fn open(bytes: &'a [u8]) -> Result<Self, CodingTableError> {
        u32::try_from(bytes.len()).map_err(|_| CodingTableError::SizeOverflow)?;
        let count = read_u32_le(bytes, 0).ok_or(CodingTableError::Truncated)?;
        if count == 0 {
            return Err(CodingTableError::EmptyTable);
        }
        let end = usize::try_from(count)
            .ok()
            .and_then(|count| count.checked_mul(CODING_RECORD_LEN))
            .and_then(|size| size.checked_add(CODING_TABLE_HEADER_LEN))
            .ok_or(CodingTableError::SizeOverflow)?;
        let records = bytes
            .get(CODING_TABLE_HEADER_LEN..end)
            .ok_or(CodingTableError::Truncated)?;
        let params = &bytes[end..];
        let mut previous = 0;
        for (index, record) in records.chunks_exact(CODING_RECORD_LEN).enumerate() {
            let end = read_u32_le(record, 4).expect("complete coding record");
            if end < previous || u64::from(end) > params.len() as u64 {
                return Err(CodingTableError::InvalidParameterEnd {
                    index: index as u32,
                    end,
                });
            }
            previous = end;
        }
        if previous as usize != params.len() {
            return Err(CodingTableError::UnreferencedParameters);
        }
        Ok(Self { records, params })
    }

    /// 返回记录数量。
    pub const fn len(self) -> usize {
        self.records.len() / CODING_RECORD_LEN
    }

    /// 判断表是否为空。
    pub const fn is_empty(self) -> bool {
        self.records.is_empty()
    }

    /// 已校验规范化编码体的字节数，包含参数。
    pub const fn byte_len(self) -> usize {
        CODING_TABLE_HEADER_LEN + self.records.len() + self.params.len()
    }

    /// 以常数时间解析一条记录及其借用参数。
    pub fn get(self, index: usize) -> Option<CodingRecord<'a>> {
        if index >= self.len() {
            return None;
        }
        let offset = index * CODING_RECORD_LEN;
        let start = if index == 0 {
            0
        } else {
            read_u32_le(self.records, offset - CODING_RECORD_LEN + 4)? as usize
        };
        let end = read_u32_le(self.records, offset + 4)? as usize;
        Some(CodingRecord::new(
            CodingId::new(read_u16_le(self.records, offset)?),
            read_u16_le(self.records, offset + 2)?,
            &self.params[start..end],
        ))
    }

    /// 返回按序号遍历全部记录的精确长度迭代器。
    pub fn iter(
        self,
    ) -> impl ExactSizeIterator<Item = CodingRecord<'a>>
    + DoubleEndedIterator
    + core::iter::FusedIterator
    + Clone
    + 'a {
        (0..self.len()).map(move |index| self.get(index).expect("validated coding ordinal"))
    }

    /// 计算编码给定记录列表所需的字节数。
    pub(crate) fn encoded_len(records: &[CodingRecord<'_>]) -> Result<usize, CodingTableError> {
        Self::encoded_iter_len(records.iter().copied())
    }

    /// 计算编码给定记录迭代器所需的字节数；空表或溢出返回错误。
    pub(crate) fn encoded_iter_len<'record>(
        records: impl ExactSizeIterator<Item = CodingRecord<'record>>,
    ) -> Result<usize, CodingTableError> {
        if records.len() == 0 {
            return Err(CodingTableError::EmptyTable);
        }
        let mut size = records
            .len()
            .checked_mul(CODING_RECORD_LEN)
            .and_then(|size| size.checked_add(CODING_TABLE_HEADER_LEN))
            .ok_or(CodingTableError::SizeOverflow)?;
        for record in records {
            size = size
                .checked_add(record.params.len())
                .ok_or(CodingTableError::SizeOverflow)?;
        }
        u32::try_from(size).map_err(|_| CodingTableError::SizeOverflow)?;
        Ok(size)
    }

    /// 将记录切片编码到输出缓冲区，返回实际写入字节数。
    #[cfg(test)]
    pub(crate) fn encode_into(
        records: &[CodingRecord<'_>],
        out: &mut [u8],
    ) -> Result<usize, CodingTableError> {
        Self::encode_iter_into(records.iter().copied(), out)
    }

    /// 将记录迭代器编码到输出缓冲区，返回实际写入字节数。
    pub(crate) fn encode_iter_into<'record>(
        records: impl ExactSizeIterator<Item = CodingRecord<'record>> + Clone,
        out: &mut [u8],
    ) -> Result<usize, CodingTableError> {
        let needed = Self::encoded_iter_len(records.clone())?;
        let out = out
            .get_mut(..needed)
            .expect("precomputed coding table capacity");
        write_u32_le(out, 0, records.len() as u32);
        let params_start = CODING_TABLE_HEADER_LEN + records.len() * CODING_RECORD_LEN;
        let mut params_end = 0;
        for (index, record) in records.enumerate() {
            let offset = CODING_TABLE_HEADER_LEN + index * CODING_RECORD_LEN;
            let start = params_start + params_end;
            params_end += record.params.len();
            out[offset..offset + CODING_RECORD_LEN]
                .copy_from_slice(&record.encode_entry(params_end as u32));
            out[start..params_start + params_end].copy_from_slice(record.params);
        }
        Ok(needed)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CodingTableError {
    Truncated,
    EmptyTable,
    InvalidParameterEnd { index: u32, end: u32 },
    UnreferencedParameters,
    SizeOverflow,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 独立的编码表测试字节序列。
    const PACKET: [u8; 32] = [
        3, 0, 0, 0, 0xef, 0xbe, 2, 0, 2, 0, 0, 0, 1, 0, 9, 0, 2, 0, 0, 0, 0xff, 0xff, 0xff, 0xff,
        4, 0, 0, 0, 10, 11, 12, 13,
    ];

    /// 验证独立字节包可往返编码，并保留序号与参数边界。
    #[test]
    fn independent_packet_preserves_ordinal_identity_and_parameter_boundaries() {
        let table = CodingTable::open(&PACKET).unwrap();
        assert_eq!(table.len(), 3);
        assert!(!table.is_empty());
        let records = [
            CodingRecord::new(CodingId::new(0xbeef), 2, &[10, 11]),
            CodingRecord::new(CodingId::new(1), 9, &[]),
            CodingRecord::new(CodingId::new(0xffff), 0xffff, &[12, 13]),
        ];
        assert!(table.iter().eq(records));
        assert!(table.iter().rev().eq(records.into_iter().rev()));
        assert_eq!(table.get(usize::MAX), None);
        assert_eq!(table.get(3), None);
        assert_eq!(
            table.get(0).unwrap().params().as_ptr(),
            PACKET[28..].as_ptr()
        );
        let mut out = [0xa5; 35];
        assert_eq!(CodingTable::encode_into(&records, &mut out), Ok(32));
        assert_eq!(&out[..32], PACKET);
        assert_eq!(&out[32..], &[0xa5; 3]);
    }

    /// 验证每个截断前缀与未引用后缀都会被拒绝。
    #[test]
    fn every_truncated_prefix_and_unreferenced_suffix_is_rejected() {
        for end in 0..PACKET.len() {
            assert!(CodingTable::open(&PACKET[..end]).is_err(), "end {end}");
        }
        let mut trailing = [0; 33];
        trailing[..32].copy_from_slice(&PACKET);
        assert_eq!(
            CodingTable::open(&trailing),
            Err(CodingTableError::UnreferencedParameters)
        );
        assert_eq!(
            CodingTable::open(&[0; 4]),
            Err(CodingTableError::EmptyTable)
        );
        assert!(CodingTable::open(&[255; 4]).is_err());
    }

    /// 验证参数结束位必须单调且恰好划分参数字节。
    #[test]
    fn parameter_ends_must_partition_the_body_monotonically() {
        for end in [1, 5, u32::MAX] {
            let mut bytes = PACKET;
            write_u32_le(&mut bytes, 16, end);
            assert_eq!(
                CodingTable::open(&bytes),
                Err(CodingTableError::InvalidParameterEnd { index: 1, end })
            );
        }
    }

    /// 验证编码校验、默认参数不占参数字节且失败时不写入。
    #[test]
    fn encoding_validation_and_default_parameters_cost_no_body_bytes() {
        let defaults = [CodingRecord::new(CodingId::new(123), 7, &[])];
        assert_eq!(CodingTable::encoded_len(&defaults), Ok(12));
        let mut out = [0xa5; 11];
        assert_eq!(
            CodingTable::encode_into(&[], &mut out),
            Err(CodingTableError::EmptyTable)
        );
        assert_eq!(out, [0xa5; 11]);
        let mut unaligned = [0; 13];
        CodingTable::encode_into(&defaults, &mut unaligned[1..]).unwrap();
        assert_eq!(
            CodingTable::open(&unaligned[1..]).unwrap().get(0),
            Some(defaults[0])
        );
    }
}
