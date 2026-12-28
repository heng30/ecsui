use alloc::{string::String, vec::Vec};
use core::mem::{self, size_of};

use super::{
    HEADER_LEN, MetaDecodeError, MetaEntryRef, MetaValueRef, MetaView, validate_payload_layout,
};
use crate::payload::envelope::{CRC_TRAILER_LEN, VERSION, checked_payload_len, write_crc_trailer};
use crate::reader::PayloadLimits;

/// 一个可编辑的有序 META 值。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MetaValue {
    Text(String),
    Bytes(Vec<u8>),
    Extension { kind: u8, flags: u8, bytes: Vec<u8> },
}

/// 一个可编辑的 META 条目。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MetaEntry {
    pub key: String,
    pub value: MetaValue,
}

impl MetaEntry {
    /// 用键与值构造一个 META 条目。
    ///
    /// # 参数
    /// - `key`: 条目键，可转换为 `String`。
    /// - `value`: 条目值。
    ///
    /// # 返回值
    /// 包含传入键与值的新 `MetaEntry`。
    pub fn new(key: impl Into<String>, value: MetaValue) -> Self {
        Self {
            key: key.into(),
            value,
        }
    }

    /// 用文本值构造一个 META 条目。
    ///
    /// # 参数
    /// - `key`: 条目键，可转换为 `String`。
    /// - `value`: 文本值，可转换为 `String`。
    ///
    /// # 返回值
    /// 值为 `MetaValue::Text` 的新 `MetaEntry`。
    pub fn text(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: MetaValue::Text(value.into()),
        }
    }

    /// 用字节值构造一个 META 条目。
    ///
    /// # 参数
    /// - `key`: 条目键，可转换为 `String`。
    /// - `value`: 字节值，可转换为 `Vec<u8>`。
    ///
    /// # 返回值
    /// 值为 `MetaValue::Bytes` 的新 `MetaEntry`。
    pub fn bytes(key: impl Into<String>, value: impl Into<Vec<u8>>) -> Self {
        Self {
            key: key.into(),
            value: MetaValue::Bytes(value.into()),
        }
    }

    /// 用扩展值构造一个 META 条目。
    ///
    /// # 参数
    /// - `key`: 条目键，可转换为 `String`。
    /// - `kind`: 扩展类型标记。
    /// - `flags`: 扩展标志位。
    /// - `bytes`: 扩展负载，可转换为 `Vec<u8>`。
    ///
    /// # 返回值
    /// 值为 `MetaValue::Extension` 的新 `MetaEntry`。
    pub fn extension(
        key: impl Into<String>,
        kind: u8,
        flags: u8,
        bytes: impl Into<Vec<u8>>,
    ) -> Self {
        Self {
            key: key.into(),
            value: MetaValue::Extension {
                kind,
                flags,
                bytes: bytes.into(),
            },
        }
    }
}

/// 可编辑的有序 META 多重映射。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Meta {
    pub entries: Vec<MetaEntry>,
}

/// 按位置修改内存中 META 时的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum MetaMutationError {
    IndexOutOfBounds { index: usize, len: usize },
    AllocationFailed,
}

/// 校验或编码可编辑 META 值时发生的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum MetaEncodeError {
    InvalidPayload(MetaDecodeError),
    EntryCountOverflow { actual: usize },
    KeyLengthOverflow { index: usize, actual: usize },
    ValueLengthOverflow { index: usize, actual: usize },
    KnownValueKindAsExtension { index: usize, kind: u8 },
    BufferTooSmall { needed: usize, available: usize },
    AllocationFailed,
}

impl From<MetaDecodeError> for MetaEncodeError {
    /// 将 `MetaDecodeError` 包装为 `MetaEncodeError::InvalidPayload`。
    ///
    /// # 参数
    /// - `value`: 底层解码错误。
    ///
    /// # 返回值
    /// 对应的编码错误。
    fn from(value: MetaDecodeError) -> Self {
        Self::InvalidPayload(value)
    }
}

impl Meta {
    /// 创建一个不含任何条目的 META 值。
    ///
    /// # 返回值
    /// 条目列表为空的 `Meta`。
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// 用给定的条目列表构造一个 META 值。
    ///
    /// # 参数
    /// - `entries`: 按线格式顺序排列的条目。
    ///
    /// # 返回值
    /// 直接持有该列表的 `Meta`。
    pub fn from_entries(entries: Vec<MetaEntry>) -> Self {
        Self { entries }
    }

    /// 在受限、可失败的分配下解码一份完整的 META 负载。
    ///
    /// 结构、资源、精确结尾与 CRC 校验都在预留任何拥有的条目、键或值存储之前完成。
    pub fn decode_with_limits(
        payload: &[u8],
        limits: &PayloadLimits,
    ) -> Result<Self, MetaDecodeError> {
        decode_payload_with_allocator(payload, limits, &mut CheckedDecodeAllocator)
    }

    /// 从已校验的 `MetaView` 解码拥有的 `Meta`，并检查解码字节预算。
    ///
    /// # 参数
    /// - `view`: 通过布局与 CRC 校验的 META 视图。
    /// - `limits`: 负载上限，提供解码字节预算。
    ///
    /// # 返回值
    /// 成功时返回包含视图全部条目的 `Meta`。
    ///
    /// # 错误
    /// 解码字节超限返回 `DecodedBytesLimitExceeded`，分配失败返回 `AllocationFailed`。
    pub(crate) fn decode_view_with_limits(
        view: MetaView<'_>,
        limits: &PayloadLimits,
    ) -> Result<Self, MetaDecodeError> {
        validate_decoded_budget(view.len(), view.meta_bytes, limits)?;
        decode_view_with_allocator(view, &mut CheckedDecodeAllocator)
    }

    /// 可失败地预留槽位后追加一个条目。
    pub fn push(&mut self, entry: MetaEntry) -> Result<(), MetaMutationError> {
        self.insert(self.entries.len(), entry)
    }

    /// 在精确位置插入一个条目，位置允许等于 `len()` 表示追加。
    pub fn insert(&mut self, index: usize, entry: MetaEntry) -> Result<(), MetaMutationError> {
        self.insert_with(index, entry, |entries| {
            entries
                .try_reserve(1)
                .map_err(|_| MetaMutationError::AllocationFailed)
        })
    }

    /// 替换一个条目并返回原值。
    pub fn replace(
        &mut self,
        index: usize,
        entry: MetaEntry,
    ) -> Result<MetaEntry, MetaMutationError> {
        let len = self.entries.len();
        let current = self
            .entries
            .get_mut(index)
            .ok_or(MetaMutationError::IndexOutOfBounds { index, len })?;
        Ok(mem::replace(current, entry))
    }

    /// 移除并返回精确位置上的条目。
    pub fn remove(&mut self, index: usize) -> Result<MetaEntry, MetaMutationError> {
        let len = self.entries.len();
        if index >= len {
            return Err(MetaMutationError::IndexOutOfBounds { index, len });
        }
        Ok(self.entries.remove(index))
    }

    /// 移除所有键完全匹配的条目，并保持其余条目的线格式顺序。
    pub fn remove_all(&mut self, key: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.key != key);
        before - self.entries.len()
    }

    /// 返回该值规范 META 负载的精确字节数。
    pub fn encoded_payload_len(&self) -> Result<usize, MetaEncodeError> {
        Ok(self.payload_plan()?.encoded_len())
    }

    /// 将规范 META 负载编码写入 `out` 开头。
    ///
    /// 完整校验先于容量检查完成。出错时不修改 `out` 的任何字节，成功时保留未使用的后缀。
    pub fn encode_payload_into(&self, out: &mut [u8]) -> Result<usize, MetaEncodeError> {
        self.payload_plan()?.copy_payload_into(out)
    }

    /// 分配并编码一份精确长度的规范 META 负载。
    pub fn encode_payload(&self) -> Result<Vec<u8>, MetaEncodeError> {
        self.payload_plan()?.payload_to_vec()
    }

    /// 构造用于计算编码长度与写出负载的编码计划。
    ///
    /// # 返回值
    /// 成功时返回借用 `self` 的 `MetaPayloadPlan`。
    ///
    /// # 错误
    /// 条数或键/值长度超限、键为空或含 NUL、存在歧义扩展编码或长度溢出时返回对应的 `MetaEncodeError`。
    pub(crate) fn payload_plan(&self) -> Result<MetaPayloadPlan<'_>, MetaEncodeError> {
        MetaPayloadPlan::new(self)
    }

    /// 用调用方提供的预留策略在指定位置插入条目。
    ///
    /// # 参数
    /// - `index`: 插入位置，允许等于当前长度表示追加。
    /// - `entry`: 要插入的条目。
    /// - `reserve`: 插入前为条目数组预留空间的可失败回调。
    ///
    /// # 错误
    /// 位置越界或预留失败时返回 `MetaMutationError`，且不修改条目列表。
    fn insert_with(
        &mut self,
        index: usize,
        entry: MetaEntry,
        reserve: impl FnOnce(&mut Vec<MetaEntry>) -> Result<(), MetaMutationError>,
    ) -> Result<(), MetaMutationError> {
        let len = self.entries.len();
        if index > len {
            return Err(MetaMutationError::IndexOutOfBounds { index, len });
        }
        reserve(&mut self.entries)?;
        self.entries.insert(index, entry);
        Ok(())
    }

    /// 使用自定义预留策略编码规范 META 负载。
    ///
    /// # 参数
    /// - `reserve`: 接收输出缓冲与所需字节数的预留回调。
    ///
    /// # 返回值
    /// 成功时返回恰好 `encoded_payload_len()` 字节的负载。
    ///
    /// # 错误
    /// 校验或分配失败时返回 `MetaEncodeError`。
    #[cfg(test)]
    fn encode_payload_with(
        &self,
        reserve: impl FnOnce(&mut Vec<u8>, usize) -> Result<(), MetaEncodeError>,
    ) -> Result<Vec<u8>, MetaEncodeError> {
        self.payload_plan()?.payload_to_vec_with(reserve)
    }
}

trait DecodeAllocator {
    /// 为条目数组预留精确容量。
    ///
    /// # 参数
    /// - `entries`: 待预留的条目数组。
    /// - `count`: 需要预留的条目数。
    ///
    /// # 错误
    /// 分配失败时返回 `MetaDecodeError::AllocationFailed`。
    fn reserve_entries(
        &mut self,
        entries: &mut Vec<MetaEntry>,
        count: usize,
    ) -> Result<(), MetaDecodeError>;

    /// 将借用的字符串复制到拥有的存储。
    ///
    /// # 参数
    /// - `value`: 要复制的字符串切片。
    ///
    /// # 返回值
    /// 成功时返回复制出的 `String`。
    ///
    /// # 错误
    /// 预留失败时返回 `MetaDecodeError::AllocationFailed`。
    fn copy_string(&mut self, value: &str) -> Result<String, MetaDecodeError>;

    /// 将借用的字节切片复制到拥有的存储。
    ///
    /// # 参数
    /// - `value`: 要复制的字节切片。
    ///
    /// # 返回值
    /// 成功时返回复制出的 `Vec<u8>`。
    ///
    /// # 错误
    /// 预留失败时返回 `MetaDecodeError::AllocationFailed`。
    fn copy_bytes(&mut self, value: &[u8]) -> Result<Vec<u8>, MetaDecodeError>;
}

struct CheckedDecodeAllocator;

impl DecodeAllocator for CheckedDecodeAllocator {
    /// 用 `try_reserve_exact` 为条目数组预留容量。
    ///
    /// # 参数
    /// - `entries`: 待预留的条目数组。
    /// - `count`: 需要预留的条目数。
    ///
    /// # 错误
    /// 分配失败时返回 `MetaDecodeError::AllocationFailed`。
    fn reserve_entries(
        &mut self,
        entries: &mut Vec<MetaEntry>,
        count: usize,
    ) -> Result<(), MetaDecodeError> {
        entries
            .try_reserve_exact(count)
            .map_err(|_| MetaDecodeError::AllocationFailed)
    }

    /// 用 `try_reserve_exact` 分配并复制字符串。
    ///
    /// # 参数
    /// - `value`: 要复制的字符串切片。
    ///
    /// # 返回值
    /// 成功时返回拥有所有权的 `String`。
    ///
    /// # 错误
    /// 分配失败时返回 `MetaDecodeError::AllocationFailed`。
    fn copy_string(&mut self, value: &str) -> Result<String, MetaDecodeError> {
        let mut owned = String::new();
        owned
            .try_reserve_exact(value.len())
            .map_err(|_| MetaDecodeError::AllocationFailed)?;
        owned.push_str(value);
        Ok(owned)
    }

    /// 用 `try_reserve_exact` 分配并复制字节切片。
    ///
    /// # 参数
    /// - `value`: 要复制的字节切片。
    ///
    /// # 返回值
    /// 成功时返回拥有所有权的 `Vec<u8>`。
    ///
    /// # 错误
    /// 分配失败时返回 `MetaDecodeError::AllocationFailed`。
    fn copy_bytes(&mut self, value: &[u8]) -> Result<Vec<u8>, MetaDecodeError> {
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(value.len())
            .map_err(|_| MetaDecodeError::AllocationFailed)?;
        owned.extend_from_slice(value);
        Ok(owned)
    }
}

/// 校验负载布局、解码预算与 CRC 后，用指定分配器复制全部 META 条目。
///
/// # 参数
/// - `payload`: 完整的 META 负载字节。
/// - `limits`: 条目数、元数据字节与解码字节上限。
/// - `allocator`: 负责预留与复制的分配器。
///
/// # 返回值
/// 成功时返回拥有的 `Meta`。
///
/// # 错误
/// 布局、预算、CRC 校验或分配失败时返回对应的 `MetaDecodeError`。
fn decode_payload_with_allocator<A: DecodeAllocator>(
    payload: &[u8],
    limits: &PayloadLimits,
    allocator: &mut A,
) -> Result<Meta, MetaDecodeError> {
    let layout = validate_payload_layout(payload, limits)?;
    validate_decoded_budget(
        usize::from(layout.entry_count()),
        layout.meta_bytes(),
        limits,
    )?;
    let view = layout.validate_crc()?;
    decode_view_with_allocator(view, allocator)
}

/// 用指定分配器将已校验的 META 视图复制为拥有的 `Meta`。
///
/// # 参数
/// - `view`: 通过布局与 CRC 校验的 META 视图。
/// - `allocator`: 负责预留与复制的分配器。
///
/// # 返回值
/// 成功时返回拥有的 `Meta`。
///
/// # 错误
/// 预留条目、键或值存储失败时返回 `MetaDecodeError::AllocationFailed`。
fn decode_view_with_allocator<A: DecodeAllocator>(
    view: MetaView<'_>,
    allocator: &mut A,
) -> Result<Meta, MetaDecodeError> {
    let mut entries = Vec::new();
    allocator.reserve_entries(&mut entries, view.len())?;
    for entry in view.entries() {
        entries.push(copy_entry(entry, allocator)?);
    }
    Ok(Meta { entries })
}

/// 将借用的条目连同键与值复制为拥有的 `MetaEntry`。
///
/// # 参数
/// - `entry`: 借用的条目引用。
/// - `allocator`: 负责分配与复制的分配器。
///
/// # 返回值
/// 成功时返回拥有的 `MetaEntry`。
///
/// # 错误
/// 任一分配失败时返回 `MetaDecodeError::AllocationFailed`。
fn copy_entry<A: DecodeAllocator>(
    entry: MetaEntryRef<'_>,
    allocator: &mut A,
) -> Result<MetaEntry, MetaDecodeError> {
    let key = allocator.copy_string(entry.key)?;
    let value = match entry.value {
        MetaValueRef::Text(value) => MetaValue::Text(allocator.copy_string(value)?),
        MetaValueRef::Bytes(value) => MetaValue::Bytes(allocator.copy_bytes(value)?),
        MetaValueRef::Extension { kind, flags, bytes } => MetaValue::Extension {
            kind,
            flags,
            bytes: allocator.copy_bytes(bytes)?,
        },
    };
    Ok(MetaEntry { key, value })
}

/// 检查解码后的条目数组与元数据字节是否超出解码字节预算。
///
/// # 参数
/// - `entry_count`: META 条目数量。
/// - `meta_bytes`: 键与值字节总数。
/// - `limits`: 提供 `max_decoded_bytes` 上限的负载限制。
///
/// # 错误
/// 超出预算返回 `DecodedBytesLimitExceeded`，大小计算溢出返回 `SizeOverflow`。
fn validate_decoded_budget(
    entry_count: usize,
    meta_bytes: usize,
    limits: &PayloadLimits,
) -> Result<(), MetaDecodeError> {
    let needed = checked_decoded_bytes(entry_count, meta_bytes)?;
    let limit = limits.max_decoded_bytes();
    if needed > limit {
        return Err(MetaDecodeError::DecodedBytesLimitExceeded { needed, limit });
    }
    Ok(())
}

/// 计算解码后条目数组与元数据字节的总需求。
///
/// # 参数
/// - `entry_count`: 条目数量。
/// - `meta_bytes`: 键与值字节总数。
///
/// # 返回值
/// 成功时返回 `entry_count * size_of::<MetaEntry>() + meta_bytes`。
///
/// # 错误
/// 乘法或加法溢出时返回 `MetaDecodeError::SizeOverflow`。
fn checked_decoded_bytes(entry_count: usize, meta_bytes: usize) -> Result<usize, MetaDecodeError> {
    entry_count
        .checked_mul(size_of::<MetaEntry>())
        .and_then(|entry_bytes| entry_bytes.checked_add(meta_bytes))
        .ok_or(MetaDecodeError::SizeOverflow)
}

#[derive(Clone, Copy)]
pub(crate) struct MetaPayloadPlan<'a> {
    meta: &'a Meta,
    entry_count: u16,
    // 供文档层消费前的有界类型化写入保留。
    #[allow(dead_code)]
    meta_bytes: usize,
    covered_len: usize,
    payload_len: usize,
}

impl<'a> MetaPayloadPlan<'a> {
    /// 为给定 META 计算条目数与编码长度，并校验各条目结构。
    ///
    /// # 参数
    /// - `meta`: 要编码的 META 值。
    ///
    /// # 错误
    /// 条目数或键/值长度超限、键为空或含 NUL、将已知值类型编码为扩展、长度计算溢出时返回对应的 `MetaEncodeError`。
    fn new(meta: &'a Meta) -> Result<Self, MetaEncodeError> {
        let entry_count = checked_entry_count(meta.entries.len())?;
        let mut entries_len = 0usize;
        let mut meta_bytes = 0usize;

        for (index, entry) in meta.entries.iter().enumerate() {
            let (_, _, value) = entry.value.wire_parts();
            let entry_len = checked_entry_wire_len(index, entry.key.len(), value.len())?;
            if entry.key.is_empty() {
                return Err(invalid_payload(MetaDecodeError::EmptyKey {
                    index: u16::try_from(index).expect("validated META entry count"),
                }));
            }
            if entry.key.as_bytes().contains(&0) {
                return Err(invalid_payload(MetaDecodeError::KeyContainsNul {
                    index: u16::try_from(index).expect("validated META entry count"),
                }));
            }
            if let Some(kind) = entry.value.known_kind_as_extension() {
                return Err(MetaEncodeError::KnownValueKindAsExtension { index, kind });
            }
            entries_len = entries_len
                .checked_add(entry_len)
                .ok_or_else(size_overflow)?;
            meta_bytes = meta_bytes
                .checked_add(entry.key.len())
                .and_then(|bytes| bytes.checked_add(value.len()))
                .ok_or_else(size_overflow)?;
        }

        let covered_len = HEADER_LEN
            .checked_add(entries_len)
            .ok_or_else(size_overflow)?;
        let payload_len = checked_payload_len(covered_len).map_err(|_| size_overflow())?;
        Ok(Self {
            meta,
            entry_count,
            meta_bytes,
            covered_len,
            payload_len,
        })
    }

    /// 返回已计算的完整规范负载字节数，包含头部、条目与 CRC 尾部。
    pub(crate) const fn encoded_len(self) -> usize {
        self.payload_len
    }

    /// 检查该计划的条目数、元数据字节与解码字节是否符合上限。
    ///
    /// # 参数
    /// - `limits`: 负载上限。
    ///
    /// # 错误
    /// 超限时返回对应的 `MetaDecodeError`。
    #[allow(dead_code)]
    pub(crate) fn validate_limits(self, limits: &PayloadLimits) -> Result<(), MetaDecodeError> {
        let count = u32::from(self.entry_count);
        if count > limits.max_meta_entries() {
            return Err(MetaDecodeError::TooManyEntries {
                count,
                limit: limits.max_meta_entries(),
            });
        }
        if self.meta_bytes > limits.max_meta_bytes() {
            return Err(MetaDecodeError::MetaBytesLimitExceeded {
                needed: self.meta_bytes,
                limit: limits.max_meta_bytes(),
            });
        }
        validate_decoded_budget(usize::from(self.entry_count), self.meta_bytes, limits)
    }

    /// 判断候选字节是否与计划的完整规范负载逐字节一致。
    ///
    /// 校验头部、每个条目、精确长度与 CRC 尾部。
    ///
    /// # 参数
    /// - `candidate`: 待比较的负载字节。
    ///
    /// # 返回值
    /// 完全一致时返回 `true`。
    #[allow(dead_code)]
    pub(crate) fn equals_payload(self, candidate: &[u8]) -> bool {
        if candidate.len() != self.payload_len {
            return false;
        }
        let expected_header = [
            VERSION,
            0,
            self.entry_count.to_le_bytes()[0],
            self.entry_count.to_le_bytes()[1],
        ];
        if candidate[..HEADER_LEN] != expected_header {
            return false;
        }

        let mut offset = HEADER_LEN;
        for entry in &self.meta.entries {
            let (kind, flags, value) = entry.value.wire_parts();
            let key_len = u16::try_from(entry.key.len()).expect("validated META key length");
            let value_len = u32::try_from(value.len()).expect("validated META value length");
            let mut header = [0; 8];
            header[..2].copy_from_slice(&key_len.to_le_bytes());
            header[2] = kind;
            header[3] = flags;
            header[4..].copy_from_slice(&value_len.to_le_bytes());
            if candidate[offset..offset + header.len()] != header {
                return false;
            }
            offset += header.len();
            if candidate[offset..offset + entry.key.len()] != *entry.key.as_bytes() {
                return false;
            }
            offset += entry.key.len();
            if candidate[offset..offset + value.len()] != *value {
                return false;
            }
            offset += value.len();
        }
        debug_assert_eq!(offset, self.covered_len);

        let (covered, trailer) = candidate.split_at(self.covered_len);
        let mut expected_trailer = [0; CRC_TRAILER_LEN];
        write_crc_trailer(covered, &mut expected_trailer);
        trailer == expected_trailer
    }

    /// 将规范负载写入 `out` 前缀并返回写入字节数。
    ///
    /// # 参数
    /// - `out`: 输出缓冲区，长度不足时不会被修改。
    ///
    /// # 返回值
    /// 成功时返回写入的负载字节数。
    ///
    /// # 错误
    /// 缓冲区不足时返回 `MetaEncodeError::BufferTooSmall`。
    fn copy_payload_into(self, out: &mut [u8]) -> Result<usize, MetaEncodeError> {
        let needed = self.encoded_len();
        if out.len() < needed {
            return Err(MetaEncodeError::BufferTooSmall {
                needed,
                available: out.len(),
            });
        }
        self.emit_payload(&mut out[..needed]);
        Ok(needed)
    }

    /// 分配并写出恰好长度的规范负载。
    ///
    /// # 返回值
    /// 成功时返回编码后的负载字节向量。
    ///
    /// # 错误
    /// 分配失败时返回 `MetaEncodeError::AllocationFailed`。
    pub(crate) fn payload_to_vec(self) -> Result<Vec<u8>, MetaEncodeError> {
        self.payload_to_vec_with(|out, needed| {
            out.try_reserve_exact(needed)
                .map_err(|_| MetaEncodeError::AllocationFailed)
        })
    }

    /// 使用自定义预留策略分配并写出规范负载。
    ///
    /// # 参数
    /// - `reserve`: 接收输出缓冲与所需字节数的预留回调。
    ///
    /// # 返回值
    /// 成功时返回编码后的负载字节向量。
    ///
    /// # 错误
    /// 预留失败时原样返回回调给出的 `MetaEncodeError`。
    fn payload_to_vec_with(
        self,
        reserve: impl FnOnce(&mut Vec<u8>, usize) -> Result<(), MetaEncodeError>,
    ) -> Result<Vec<u8>, MetaEncodeError> {
        let needed = self.encoded_len();
        let mut out = Vec::new();
        reserve(&mut out, needed)?;
        out.resize(needed, 0);
        self.emit_payload(&mut out);
        Ok(out)
    }

    /// 将头部、条目数据与 CRC 尾部写入按计划长度准备的切片。
    ///
    /// # 参数
    /// - `out`: 长度必须等于 `encoded_len()` 的输出切片。
    ///
    /// # Panic
    /// 调试构建中若 `out` 长度与计划不符会触发 `debug_assert_eq!`；尾部长度不是 `CRC_TRAILER_LEN` 时 `expect` 会 panic。
    fn emit_payload(self, out: &mut [u8]) {
        debug_assert_eq!(out.len(), self.payload_len);
        let (covered, trailer) = out.split_at_mut(self.covered_len);
        covered[0] = VERSION;
        covered[1] = 0;
        covered[2..4].copy_from_slice(&self.entry_count.to_le_bytes());

        let mut offset = HEADER_LEN;
        for entry in &self.meta.entries {
            let (kind, flags, value) = entry.value.wire_parts();
            let key_len = u16::try_from(entry.key.len()).expect("validated META key length");
            let value_len = u32::try_from(value.len()).expect("validated META value length");
            covered[offset..offset + 2].copy_from_slice(&key_len.to_le_bytes());
            covered[offset + 2] = kind;
            covered[offset + 3] = flags;
            covered[offset + 4..offset + 8].copy_from_slice(&value_len.to_le_bytes());
            offset += 8;
            covered[offset..offset + entry.key.len()].copy_from_slice(entry.key.as_bytes());
            offset += entry.key.len();
            covered[offset..offset + value.len()].copy_from_slice(value);
            offset += value.len();
        }
        debug_assert_eq!(offset, covered.len());
        let trailer: &mut [u8; CRC_TRAILER_LEN] =
            trailer.try_into().expect("validated META trailer length");
        write_crc_trailer(covered, trailer);
    }
}

impl MetaValue {
    /// 当值是非规范编码的扩展（类型为 0 或 1 且 `flags` 非 0）时返回其类型标记。
    ///
    /// # 返回值
    /// 满足条件时返回 `Some(kind)`，否则返回 `None`。
    fn known_kind_as_extension(&self) -> Option<u8> {
        match self {
            Self::Extension { kind, flags, .. } if *flags == 0 && (*kind == 0 || *kind == 1) => {
                Some(*kind)
            }
            _ => None,
        }
    }

    /// 返回值在线格式中的类型标记、`flags` 与字节切片。
    ///
    /// # 返回值
    /// `(kind, flags, bytes)` 三元组。
    fn wire_parts(&self) -> (u8, u8, &[u8]) {
        match self {
            Self::Text(value) => (0, 0, value.as_bytes()),
            Self::Bytes(value) => (1, 0, value),
            Self::Extension { kind, flags, bytes } => (*kind, *flags, bytes),
        }
    }
}

/// 将条目数量转换为线格式使用的 `u16`。
///
/// # 参数
/// - `actual`: 实际条目数量。
///
/// # 返回值
/// 不超过 `u16::MAX` 时返回 `Ok(count)`。
///
/// # 错误
/// 超出范围时返回 `MetaEncodeError::EntryCountOverflow`。
fn checked_entry_count(actual: usize) -> Result<u16, MetaEncodeError> {
    u16::try_from(actual).map_err(|_| MetaEncodeError::EntryCountOverflow { actual })
}

/// 校验键与值长度并计算单条目的线格式长度。
///
/// 线格式长度为 8 字节头部加键长度加值长度。
///
/// # 参数
/// - `index`: 条目索引，用于错误报告。
/// - `key_len`: 键字节数。
/// - `value_len`: 值字节数。
///
/// # 返回值
/// 成功时返回该条目的线格式字节数。
///
/// # 错误
/// 键长度超过 `u16::MAX` 返回 `KeyLengthOverflow`，值长度超过 `u32::MAX` 返回 `ValueLengthOverflow`，求和溢出返回 `InvalidPayload(SizeOverflow)`。
fn checked_entry_wire_len(
    index: usize,
    key_len: usize,
    value_len: usize,
) -> Result<usize, MetaEncodeError> {
    u16::try_from(key_len).map_err(|_| MetaEncodeError::KeyLengthOverflow {
        index,
        actual: key_len,
    })?;
    u32::try_from(value_len).map_err(|_| MetaEncodeError::ValueLengthOverflow {
        index,
        actual: value_len,
    })?;
    8usize
        .checked_add(key_len)
        .and_then(|len| len.checked_add(value_len))
        .ok_or_else(size_overflow)
}

/// 将解码错误包装为编码阶段的 `InvalidPayload`。
fn invalid_payload(error: MetaDecodeError) -> MetaEncodeError {
    MetaEncodeError::InvalidPayload(error)
}

/// 构造表示长度计算溢出的编码错误。
fn size_overflow() -> MetaEncodeError {
    invalid_payload(MetaDecodeError::SizeOverflow)
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;
    use crate::payload::envelope::EnvelopeError;

    /// 空 META 的规范负载字面量（含 CRC 尾部）。
    const EMPTY: [u8; 8] = [0x01, 0x00, 0x00, 0x00, 0x79, 0xb8, 0xf8, 0x99];
    /// 单文本条目 META 的规范负载字面量（键 `k`、值 `v`，含 CRC 尾部）。
    const TEXT: [u8; 18] = [
        0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x6b, 0x76, 0x20,
        0x0a, 0xe0, 0xcc,
    ];
    /// 单字节条目 META 的规范负载字面量（键 `b`、值 `[0x00, 0xff]`，含 CRC 尾部）。
    const BYTES: [u8; 19] = [
        0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x62, 0x00, 0xff,
        0xe3, 0x2b, 0x85, 0x94,
    ];
    /// 单扩展条目 META 的规范负载字面量（键 `x`、kind `0x80`、flags `0xa5`，含 CRC 尾部）。
    const EXTENSION: [u8; 21] = [
        0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0x80, 0xa5, 0x04, 0x00, 0x00, 0x00, 0x78, 0xde, 0xad,
        0xbe, 0xef, 0xdd, 0x4a, 0x22, 0xdb,
    ];

    /// 构造包含一个文本条目与一个字节条目的测试用 META。
    ///
    /// # 返回值
    /// 包含键 `a` 对应 `12` 与键 `bc` 对应 `[3]` 的 `Meta`。
    fn sample_meta() -> Meta {
        Meta::from_entries(vec![
            MetaEntry::text("a", "12"),
            MetaEntry::bytes("bc", vec![3]),
        ])
    }

    /// 按条目结构体与键值字节统计指定 META 的解码字节需求。
    ///
    /// # 参数
    /// - `meta`: 要估算的 META 值。
    ///
    /// # 返回值
    /// 条目数组字节数与键值总字节数之和。
    fn decoded_bytes(meta: &Meta) -> usize {
        meta.entries.len() * size_of::<MetaEntry>()
            + meta
                .entries
                .iter()
                .map(|entry| entry.key.len() + entry.value.wire_parts().2.len())
                .sum::<usize>()
    }

    /// 断言非法 META 在长度、写切片与分配编码三条路径上都返回指定错误，且不修改输出。
    ///
    /// # 参数
    /// - `meta`: 待编码的非法 META。
    /// - `expected`: 期望返回的编码错误。
    fn assert_invalid(meta: &Meta, expected: MetaEncodeError) {
        let mut out = [0xa5; 1];
        assert_eq!(meta.encoded_payload_len(), Err(expected));
        assert_eq!(meta.encode_payload_into(&mut out), Err(expected));
        assert_eq!(meta.encode_payload(), Err(expected));
        assert_eq!(out, [0xa5]);
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum ReserveRequest {
        Entries(usize),
        String(usize),
        Bytes(usize),
    }

    #[derive(Default)]
    struct TrackingAllocator {
        fail_at: Option<usize>,
        requests: Vec<ReserveRequest>,
    }

    impl TrackingAllocator {
        /// 构造在第 `fail_at` 次预留调用时失败并记录请求的分配器。
        ///
        /// # 参数
        /// - `fail_at`: 从 0 开始计数的失败调用序号。
        ///
        /// # 返回值
        /// 新的 `TrackingAllocator`。
        fn failing(fail_at: usize) -> Self {
            Self {
                fail_at: Some(fail_at),
                requests: Vec::new(),
            }
        }

        /// 记录一次预留请求，并在序号匹配失败点时返回分配错误。
        ///
        /// # 参数
        /// - `request`: 本次预留请求的描述。
        ///
        /// # 返回值
        /// 未命中失败点时返回 `Ok(())`。
        ///
        /// # 错误
        /// 命中 `fail_at` 时返回 `MetaDecodeError::AllocationFailed`。
        fn record(&mut self, request: ReserveRequest) -> Result<(), MetaDecodeError> {
            let call = self.requests.len();
            self.requests.push(request);
            if self.fail_at == Some(call) {
                return Err(MetaDecodeError::AllocationFailed);
            }
            Ok(())
        }
    }

    impl DecodeAllocator for TrackingAllocator {
        /// 记录条目数组的预留请求，再委托给 `CheckedDecodeAllocator` 预留。
        ///
        /// # 参数
        /// - `entries`: 待预留的条目数组。
        /// - `count`: 需要预留的条目数。
        ///
        /// # 错误
        /// 命中失败点时返回 `MetaDecodeError::AllocationFailed`，否则透传预留结果。
        fn reserve_entries(
            &mut self,
            entries: &mut Vec<MetaEntry>,
            count: usize,
        ) -> Result<(), MetaDecodeError> {
            self.record(ReserveRequest::Entries(count))?;
            CheckedDecodeAllocator.reserve_entries(entries, count)
        }

        /// 记录字符串预留请求，再委托给 `CheckedDecodeAllocator` 复制。
        ///
        /// # 参数
        /// - `value`: 要复制的字符串切片。
        ///
        /// # 返回值
        /// 成功时返回复制出的 `String`。
        ///
        /// # 错误
        /// 命中失败点或分配失败时返回 `MetaDecodeError::AllocationFailed`。
        fn copy_string(&mut self, value: &str) -> Result<String, MetaDecodeError> {
            self.record(ReserveRequest::String(value.len()))?;
            CheckedDecodeAllocator.copy_string(value)
        }

        /// 记录字节预留请求，再委托给 `CheckedDecodeAllocator` 复制。
        ///
        /// # 参数
        /// - `value`: 要复制的字节切片。
        ///
        /// # 返回值
        /// 成功时返回复制出的 `Vec<u8>`。
        ///
        /// # 错误
        /// 命中失败点或分配失败时返回 `MetaDecodeError::AllocationFailed`。
        fn copy_bytes(&mut self, value: &[u8]) -> Result<Vec<u8>, MetaDecodeError> {
            self.record(ReserveRequest::Bytes(value.len()))?;
            CheckedDecodeAllocator.copy_bytes(value)
        }
    }

    /// 断言独立字面量在 `Meta::decode_with_limits` 与规范编码之间往返一致。
    #[test]
    fn owned_values_decode_and_encode_the_independent_literals() {
        let cases = [
            (Meta::new(), EMPTY.as_slice()),
            (
                Meta::from_entries(vec![MetaEntry::text("k", "v")]),
                TEXT.as_slice(),
            ),
            (
                Meta::from_entries(vec![MetaEntry::bytes("b", vec![0x00, 0xff])]),
                BYTES.as_slice(),
            ),
            (
                Meta::from_entries(vec![MetaEntry::extension(
                    "x",
                    0x80,
                    0xa5,
                    vec![0xde, 0xad, 0xbe, 0xef],
                )]),
                EXTENSION.as_slice(),
            ),
        ];

        for (expected, literal) in cases {
            let decoded = Meta::decode_with_limits(literal, &PayloadLimits::HOST).unwrap();
            assert_eq!(decoded, expected);
            assert_eq!(expected.encoded_payload_len(), Ok(literal.len()));
            assert_eq!(expected.encode_payload().unwrap(), literal);
        }
    }

    /// 断言所有非规范 kind/flags 组合都作为扩展原样往返。
    #[test]
    fn every_noncanonical_kind_flags_pair_round_trips_as_an_extension() {
        let meta = Meta::from_entries(vec![
            MetaEntry::extension("text-flags", 0, 1, vec![0xff]),
            MetaEntry::extension("bytes-flags", 1, 0x80, vec![0xfe]),
            MetaEntry::extension("reserved", 2, 0, vec![0xfd]),
            MetaEntry::extension("application", 0xff, 0xa5, vec![0xfc]),
        ]);
        let payload = meta.encode_payload().unwrap();
        let decoded = Meta::decode_with_limits(&payload, &PayloadLimits::HOST).unwrap();
        assert_eq!(decoded, meta);
        assert_eq!(decoded.encode_payload().unwrap(), payload);
    }

    /// 断言解码预算检查先于 CRC 校验与任何拥有的存储预留。
    #[test]
    fn decoded_budget_precedes_crc_and_every_owned_reserve() {
        let meta = sample_meta();
        let payload = meta.encode_payload().unwrap();
        let needed = decoded_bytes(&meta);
        let exact = PayloadLimits::HOST
            .with_max_meta_entries(2)
            .with_max_meta_bytes(6)
            .with_max_decoded_bytes(needed);

        let mut corrupt = payload.clone();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0x80;

        let mut limited_allocator = TrackingAllocator::default();
        assert_eq!(
            decode_payload_with_allocator(
                &corrupt,
                &exact.with_max_decoded_bytes(needed - 1),
                &mut limited_allocator,
            ),
            Err(MetaDecodeError::DecodedBytesLimitExceeded {
                needed,
                limit: needed - 1,
            })
        );
        assert!(limited_allocator.requests.is_empty());

        let mut crc_allocator = TrackingAllocator::default();
        assert!(matches!(
            decode_payload_with_allocator(&corrupt, &exact, &mut crc_allocator),
            Err(MetaDecodeError::CrcMismatch { .. })
        ));
        assert!(crc_allocator.requests.is_empty());

        let mut allocator = TrackingAllocator::default();
        assert_eq!(
            decode_payload_with_allocator(&payload, &exact, &mut allocator),
            Ok(meta)
        );
        assert_eq!(
            allocator.requests,
            [
                ReserveRequest::Entries(2),
                ReserveRequest::String(1),
                ReserveRequest::String(2),
                ReserveRequest::String(2),
                ReserveRequest::Bytes(1),
            ]
        );
    }

    /// 断言拥有的解码在任一组件预留失败时都返回 `AllocationFailed`。
    #[test]
    fn owned_decode_reports_every_component_reserve_failure() {
        let meta = sample_meta();
        let payload = meta.encode_payload().unwrap();
        let limits = PayloadLimits::HOST.with_max_decoded_bytes(decoded_bytes(&meta));
        let request_count = 5;

        for fail_at in 0..request_count {
            let mut allocator = TrackingAllocator::failing(fail_at);
            assert_eq!(
                decode_payload_with_allocator(&payload, &limits, &mut allocator),
                Err(MetaDecodeError::AllocationFailed)
            );
            assert_eq!(allocator.requests.len(), fail_at + 1);
        }
    }

    /// 断言按位置增删改保持顺序，且失败时不修改原状态或指针。
    #[test]
    fn positional_crud_preserves_order_and_is_failure_atomic() {
        let mut meta =
            Meta::from_entries(vec![MetaEntry::text("a", "0"), MetaEntry::text("a", "2")]);
        meta.insert(1, MetaEntry::text("a", "1")).unwrap();
        meta.push(MetaEntry::new("A", MetaValue::Text(String::from("3"))))
            .unwrap();
        assert_eq!(
            meta.entries
                .iter()
                .map(|entry| entry.value.wire_parts().2)
                .collect::<Vec<_>>(),
            [
                b"0".as_slice(),
                b"1".as_slice(),
                b"2".as_slice(),
                b"3".as_slice()
            ]
        );

        let snapshot = meta.clone();
        let pointer = meta.entries.as_ptr();
        assert_eq!(
            meta.insert_with(1, MetaEntry::text("x", "x"), |_| {
                Err(MetaMutationError::AllocationFailed)
            }),
            Err(MetaMutationError::AllocationFailed)
        );
        assert_eq!(meta, snapshot);
        assert_eq!(meta.entries.as_ptr(), pointer);
        assert_eq!(
            meta.insert_with(99, MetaEntry::text("x", "x"), |_| unreachable!()),
            Err(MetaMutationError::IndexOutOfBounds { index: 99, len: 4 })
        );

        let replaced = meta.replace(1, MetaEntry::bytes("b", vec![9])).unwrap();
        assert_eq!(replaced, MetaEntry::text("a", "1"));
        assert_eq!(meta.remove(1).unwrap(), MetaEntry::bytes("b", vec![9]));
        assert_eq!(meta.remove_all("a"), 2);
        assert_eq!(meta.remove_all("a"), 0);
        assert_eq!(meta.entries, [MetaEntry::text("A", "3")]);
        assert_eq!(
            meta.replace(1, MetaEntry::text("x", "x")),
            Err(MetaMutationError::IndexOutOfBounds { index: 1, len: 1 })
        );
        assert_eq!(
            meta.remove(1),
            Err(MetaMutationError::IndexOutOfBounds { index: 1, len: 1 })
        );
    }

    /// 断言受检编码器先拒绝空键、含 NUL 的键与歧义扩展编码。
    #[test]
    fn checked_encoder_rejects_invalid_keys_and_ambiguous_extensions_first() {
        let empty = Meta::from_entries(vec![MetaEntry::text("", "value")]);
        assert_invalid(
            &empty,
            invalid_payload(MetaDecodeError::EmptyKey { index: 0 }),
        );

        let nul = Meta::from_entries(vec![MetaEntry::text("bad\0key", "value")]);
        assert_invalid(
            &nul,
            invalid_payload(MetaDecodeError::KeyContainsNul { index: 0 }),
        );

        for (kind, value) in [(0, vec![0xff]), (1, vec![0xfe])] {
            let ambiguous = Meta::from_entries(vec![MetaEntry::extension("key", kind, 0, value)]);
            assert_invalid(
                &ambiguous,
                MetaEncodeError::KnownValueKindAsExtension { index: 0, kind },
            );
        }

        let mut out = [0xa5; 1];
        assert_eq!(
            empty.encode_payload_into(&mut out),
            Err(invalid_payload(MetaDecodeError::EmptyKey { index: 0 }))
        );
        assert_eq!(out, [0xa5]);
        assert_eq!(
            empty.encode_payload_with(|_, _| unreachable!()),
            Err(invalid_payload(MetaDecodeError::EmptyKey { index: 0 }))
        );
    }

    /// 断言写入编码在缓冲区不足时保持原子、成功时保留未用后缀，且分配可失败。
    #[test]
    fn encode_into_is_failure_atomic_suffix_safe_and_reserve_fallible() {
        let meta = sample_meta();
        let expected = meta.encode_payload().unwrap();
        let needed = expected.len();

        let mut short = vec![0xa5; needed - 1];
        let before = short.clone();
        assert_eq!(
            meta.encode_payload_into(&mut short),
            Err(MetaEncodeError::BufferTooSmall {
                needed,
                available: needed - 1,
            })
        );
        assert_eq!(short, before);

        let mut out = vec![0xa5; needed + 3];
        assert_eq!(meta.encode_payload_into(&mut out), Ok(needed));
        assert_eq!(&out[..needed], expected);
        assert_eq!(&out[needed..], &[0xa5; 3]);

        assert_eq!(
            meta.encode_payload_with(|_, requested| {
                assert_eq!(requested, needed);
                Err(MetaEncodeError::AllocationFailed)
            }),
            Err(MetaEncodeError::AllocationFailed)
        );
        let mut requested = 0;
        let encoded = meta
            .encode_payload_with(|out, needed| {
                requested = needed;
                out.try_reserve_exact(needed)
                    .map_err(|_| MetaEncodeError::AllocationFailed)
            })
            .unwrap();
        assert_eq!(requested, needed);
        assert_eq!(encoded, expected);
    }

    /// 断言编码计划只接受完整且规范的负载，拒绝任意字节改动、多出或截断。
    #[test]
    fn payload_plan_matches_only_the_complete_canonical_payload() {
        let meta = sample_meta();
        let plan = meta.payload_plan().unwrap();
        let mut payload = meta.encode_payload().unwrap();
        assert!(plan.equals_payload(&payload));

        for index in 0..payload.len() {
            payload[index] ^= 0x80;
            assert!(!plan.equals_payload(&payload), "changed byte {index}");
            payload[index] ^= 0x80;
        }

        payload[12] ^= 1;
        let covered_len = payload.len() - CRC_TRAILER_LEN;
        let (covered, trailer) = payload.split_at_mut(covered_len);
        let trailer: &mut [u8; CRC_TRAILER_LEN] = trailer.try_into().unwrap();
        write_crc_trailer(covered, trailer);
        assert!(!plan.equals_payload(&payload));

        payload.push(0);
        assert!(!plan.equals_payload(&payload));
        payload.truncate(plan.encoded_len() - 1);
        assert!(!plan.equals_payload(&payload));
    }

    /// 断言计划按精确的条目数、元数据字节和解码字节预算校验上限。
    #[test]
    fn plan_limits_use_exact_entry_meta_and_decoded_budgets() {
        let meta = sample_meta();
        let plan = meta.payload_plan().unwrap();
        let decoded = decoded_bytes(&meta);
        let exact = PayloadLimits::HOST
            .with_max_meta_entries(2)
            .with_max_meta_bytes(6)
            .with_max_decoded_bytes(decoded);
        assert_eq!(plan.validate_limits(&exact), Ok(()));
        assert_eq!(
            plan.validate_limits(&exact.with_max_meta_entries(1)),
            Err(MetaDecodeError::TooManyEntries { count: 2, limit: 1 })
        );
        assert_eq!(
            plan.validate_limits(&exact.with_max_meta_bytes(5)),
            Err(MetaDecodeError::MetaBytesLimitExceeded {
                needed: 6,
                limit: 5,
            })
        );
        assert_eq!(
            plan.validate_limits(&exact.with_max_decoded_bytes(decoded - 1)),
            Err(MetaDecodeError::DecodedBytesLimitExceeded {
                needed: decoded,
                limit: decoded - 1,
            })
        );

        let empty = Meta::new();
        assert_eq!(
            empty.payload_plan().unwrap().validate_limits(
                &PayloadLimits::HOST
                    .with_max_meta_entries(0)
                    .with_max_meta_bytes(0)
                    .with_max_decoded_bytes(0),
            ),
            Ok(())
        );
    }

    /// 断言尺寸辅助函数覆盖每种线格式表示的边界与溢出错误。
    #[test]
    fn sizing_helpers_cover_every_wire_representation_boundary() {
        assert_eq!(checked_entry_count(u16::MAX as usize), Ok(u16::MAX));
        assert_eq!(
            checked_entry_count(u16::MAX as usize + 1),
            Err(MetaEncodeError::EntryCountOverflow {
                actual: u16::MAX as usize + 1,
            })
        );
        assert!(checked_entry_wire_len(3, u16::MAX as usize, 0).is_ok());
        assert_eq!(
            checked_entry_wire_len(3, u16::MAX as usize + 1, 0),
            Err(MetaEncodeError::KeyLengthOverflow {
                index: 3,
                actual: u16::MAX as usize + 1,
            })
        );

        #[cfg(target_pointer_width = "64")]
        {
            assert!(checked_entry_wire_len(4, 1, u32::MAX as usize).is_ok());
            assert_eq!(
                checked_entry_wire_len(4, 1, u32::MAX as usize + 1),
                Err(MetaEncodeError::ValueLengthOverflow {
                    index: 4,
                    actual: u32::MAX as usize + 1,
                })
            );

            let largest_value = u32::MAX as usize - 17;
            let largest_entry = checked_entry_wire_len(0, 1, largest_value).unwrap();
            let largest_covered = HEADER_LEN + largest_entry;
            assert_eq!(checked_payload_len(largest_covered), Ok(u32::MAX as usize));
            assert_eq!(
                checked_payload_len(largest_covered + 1),
                Err(EnvelopeError::SizeOverflow)
            );
        }
    }
}
