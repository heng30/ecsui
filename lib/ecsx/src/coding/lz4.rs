use super::{
    CodingId,
    buffer::{BufferError, Cursor},
};
use crate::media::CodingRecord;

mod encode;
pub use encode::Lz4Encoder;

#[cfg(test)]
mod tests;

/// 独立 LZ4 块，解码长度由调用方提供。
///
/// 块不包含帧、长度前缀、外部字典或跨单元历史。最后一个序列只包含字面量，
/// 并使用零匹配半字节。带匹配的块至少保留 5 个结尾字面量，且最后一个匹配
/// 起始于结束前至少 12 个解码字节处。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Lz4;

impl Lz4 {
    /// 创建默认的 LZ4 编解码器。
    ///
    /// # 返回值
    /// 返回 `Lz4` 的无状态实例。
    pub const fn new() -> Self {
        Self
    }
    /// 建议的哈希表长度，单位为 `u32` 项（4 KiB）；调用方可自行调整。
    pub const TABLE_LEN: usize = 1024;

    /// 借用一张大小为 2 的幂且含 `16..=65536` 个 `u32` 项的哈希表。
    pub fn encoder(self, table: &mut [u32]) -> Result<Lz4Encoder<'_>, Lz4Error> {
        Lz4Encoder::new(table)
    }

    /// 使用带溢出检查的算术与 `u32` 输入限制计算保守块上界。
    pub fn encoded_bound(self, bytes: usize) -> Result<usize, Lz4Error> {
        self.validate_len(bytes)?;
        bytes
            .checked_add(bytes / 255)
            .and_then(|n| n.checked_add(16))
            .ok_or(Lz4Error::SizeOverflow)
    }

    /// 校验输入长度可容纳于 `u32`。
    ///
    /// # 参数
    /// - `bytes`: 待校验的输入字节数。
    ///
    /// # 错误
    /// 长度超出 `u32::MAX` 时返回 `Lz4Error::InputTooLarge`。
    fn validate_len(self, bytes: usize) -> Result<(), Lz4Error> {
        u32::try_from(bytes)
            .map(|_| ())
            .map_err(|_| Lz4Error::InputTooLarge { bytes })
    }
    /// 返回该编解码器对应的编码记录。
    ///
    /// # 返回值
    /// 返回编码标识为 `LZ4`、修订号为 1、不带参数的记录。
    pub const fn record(self) -> CodingRecord<'static> {
        CodingRecord::new(CodingId::LZ4, 1, &[])
    }
    /// 从编码记录恢复 LZ4 配置，并校验编码标识、修订号与参数。
    ///
    /// # 参数
    /// - `record`: 待解析的编码记录。
    ///
    /// # 返回值
    /// 校验通过时返回 `Lz4` 实例。
    ///
    /// # 错误
    /// 编码标识不是 `LZ4`、修订号不是 1 或携带参数时返回 `Lz4Error`。
    pub fn from_record(record: CodingRecord<'_>) -> Result<Self, Lz4Error> {
        if record.id() != CodingId::LZ4 {
            return Err(Lz4Error::UnexpectedCoding(record.id()));
        }
        if record.revision() != 1 {
            return Err(Lz4Error::UnsupportedRevision(record.revision()));
        }
        if !record.params().is_empty() {
            return Err(Lz4Error::UnexpectedParameters);
        }
        Ok(Self)
    }

    /// 在不分配历史缓冲区的情况下校验每个序列与反向引用。
    ///
    /// 成功的预检会消费完整输入并恰好产生 `decoded_len` 字节。输出容量在
    /// 执行阶段单独检查。
    pub fn plan(self, input: &[u8], decoded_len: usize) -> Result<Lz4DecodePlan<'_>, Lz4Error> {
        let mut cursor = Cursor::new(input);
        let mut remaining = decoded_len;
        let mut last_match_remaining = None;
        loop {
            let sequence = Sequence::read(&mut cursor)?;
            remaining =
                remaining
                    .checked_sub(sequence.literals.len())
                    .ok_or(Lz4Error::OutputOverflow {
                        remaining,
                        count: sequence.literals.len(),
                    })?;
            if let Some((distance, len)) = sequence.match_ {
                let produced = decoded_len - remaining;
                if distance == 0 || usize::from(distance) > produced {
                    return Err(Lz4Error::InvalidOffset { distance, produced });
                }
                last_match_remaining = Some(remaining);
                remaining = remaining.checked_sub(len).ok_or(Lz4Error::OutputOverflow {
                    remaining,
                    count: len,
                })?;
            } else {
                if remaining != 0 {
                    return Err(Lz4Error::DecodedSizeMismatch {
                        expected: decoded_len,
                        actual: decoded_len - remaining,
                    });
                }
                if last_match_remaining.is_some_and(|len| len < 12 || sequence.literals.len() < 5) {
                    return Err(Lz4Error::InvalidBlockEnd);
                }
                break;
            }
        }
        Ok(Lz4DecodePlan { input, decoded_len })
    }
}

struct Sequence<'a> {
    literals: &'a [u8],
    match_: Option<(u16, usize)>,
}
impl<'a> Sequence<'a> {
    /// 从游标读取一个 LZ4 序列，包括字面量与可选的匹配。
    ///
    /// # 参数
    /// - `cursor`: 待读取的输入游标。
    ///
    /// # 返回值
    /// 返回解析得到的序列；块末尾只有字面量时匹配为 `None`。
    ///
    /// # 错误
    /// 输入截断、扩展长度溢出、末尾匹配半字节非零或长度计算溢出时返回
    /// `Lz4Error`。
    fn read(cursor: &mut Cursor<'a>) -> Result<Self, Lz4Error> {
        let token = cursor.byte()?;
        let literal_len = Self::length(cursor, token >> 4)?;
        let literals = cursor.take(literal_len)?;
        let match_ = if cursor.is_empty() {
            if token & 15 != 0 {
                return Err(Lz4Error::InvalidBlockEnd);
            }
            None
        } else {
            let bytes = cursor.take(2)?;
            let distance = u16::from_le_bytes([bytes[0], bytes[1]]);
            let len = Self::length(cursor, token & 15)?
                .checked_add(4)
                .ok_or(Lz4Error::SizeOverflow)?;
            Some((distance, len))
        };
        Ok(Self { literals, match_ })
    }
    /// 读取以半字节为起点的长度编码，并在半字节为 15 时继续读取扩展字节。
    ///
    /// # 参数
    /// - `cursor`: 待读取的输入游标。
    /// - `nibble`: 低 4 位或高 4 位的初始长度值。
    ///
    /// # 返回值
    /// 返回完整长度值。
    ///
    /// # 错误
    /// 输入截断时返回 `Lz4Error::Truncated`；长度累加溢出时返回
    /// `Lz4Error::SizeOverflow`。
    fn length(cursor: &mut Cursor<'_>, nibble: u8) -> Result<usize, Lz4Error> {
        let mut len = usize::from(nibble);
        if nibble == 15 {
            loop {
                let byte = cursor.byte()?;
                len = len
                    .checked_add(usize::from(byte))
                    .ok_or(Lz4Error::SizeOverflow)?;
                if byte != 255 {
                    break;
                }
            }
        }
        Ok(len)
    }
}

/// 不可变、已验证的块，不依赖外部字典或临时输出。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lz4DecodePlan<'a> {
    input: &'a [u8],
    decoded_len: usize,
}
impl<'a> Lz4DecodePlan<'a> {
    /// 返回解码使用的 LZ4 编解码器。
    ///
    /// # 返回值
    /// 返回 `Lz4` 实例。
    pub const fn codec(self) -> Lz4 {
        Lz4
    }
    /// 返回已验证的输入块切片。
    ///
    /// # 返回值
    /// 返回该计划借用的输入块字节。
    pub const fn input(self) -> &'a [u8] {
        self.input
    }
    /// 返回解码后的字节数。
    ///
    /// # 返回值
    /// 返回构造计划时提供的目标解码长度。
    pub const fn decoded_len(self) -> usize {
        self.decoded_len
    }
    /// 解码到调用方内存，保留输出后缀，且出错时不修改任何字节。
    pub fn decode_into(self, output: &mut [u8]) -> Result<usize, Lz4Error> {
        if output.len() < self.decoded_len {
            return Err(Lz4Error::OutputTooSmall {
                needed: self.decoded_len,
                available: output.len(),
            });
        }
        let mut position = 0;
        self.for_each_sequence(|literals, match_| {
            let end = position + literals.len();
            output[position..end].copy_from_slice(literals);
            position = end;
            if let Some((distance, len)) = match_ {
                let source = position - usize::from(distance);
                let end = position + len;
                while position < end {
                    let count = (position - source).min(end - position);
                    output.copy_within(source..source + count, position);
                    position += count;
                }
            }
        });
        Ok(self.decoded_len)
    }
    /// 遍历块中的每个序列及其可选的匹配信息。
    ///
    /// # 参数
    /// - `consume`: 对每个序列的字面量与可选 `(distance, len)` 匹配调用的回调。
    pub(crate) fn for_each_sequence(self, mut consume: impl FnMut(&[u8], Option<(u16, usize)>)) {
        let mut cursor = Cursor::new(self.input);
        while !cursor.is_empty() {
            let sequence = Sequence::read(&mut cursor).expect("validated LZ4 block");
            consume(sequence.literals, sequence.match_);
        }
    }
}

/// 无效的 LZ4 配置、序列、解码长度或调用方输出容量。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Lz4Error {
    InvalidWorkspace { entries: usize },
    InputTooLarge { bytes: usize },
    UnexpectedCoding(CodingId),
    UnsupportedRevision(u16),
    UnexpectedParameters,
    SizeOverflow,
    Truncated { offset: usize },
    InvalidOffset { distance: u16, produced: usize },
    InvalidBlockEnd,
    OutputOverflow { remaining: usize, count: usize },
    DecodedSizeMismatch { expected: usize, actual: usize },
    OutputTooSmall { needed: usize, available: usize },
}
impl From<BufferError> for Lz4Error {
    /// 将缓冲区错误转换为 LZ4 错误。
    ///
    /// # 参数
    /// - `error`: 待转换的缓冲区错误。
    ///
    /// # 返回值
    /// 返回对应的 `Lz4Error` 变体。
    fn from(error: BufferError) -> Self {
        match error {
            BufferError::SizeOverflow => Self::SizeOverflow,
            BufferError::Truncated { offset } => Self::Truncated { offset },
        }
    }
}
