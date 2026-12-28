use super::{Lz4, Lz4Error};
use crate::coding::buffer::{BufferError, Emitter};

/// 独立的 LZ4 编码器，借用一张由调用方持有的固定大小哈希表。
///
/// 表大小只影响压缩选择，不影响块格式。每趟编码都会重置表内容；全程不分配、
/// 不扩容，也不保留输入。
#[derive(Debug)]
pub struct Lz4Encoder<'a> {
    table: &'a mut [u32],
    shift: u32,
}
impl<'a> Lz4Encoder<'a> {
    /// 校验并借用哈希表创建编码器。
    ///
    /// # 参数
    /// - `table`: 可变的哈希表工作区，长度须为 `16..=65536` 内的 2 的幂。
    ///
    /// # 返回值
    /// 返回借用该表的 `Lz4Encoder`。
    ///
    /// # 错误
    /// 表长不是 `16..=65536` 内的 2 的幂时返回 `Lz4Error::InvalidWorkspace`。
    pub(super) fn new(table: &'a mut [u32]) -> Result<Self, Lz4Error> {
        if !(16..=65536).contains(&table.len()) || !table.len().is_power_of_two() {
            return Err(Lz4Error::InvalidWorkspace {
                entries: table.len(),
            });
        }
        let shift = 32 - table.len().trailing_zeros();
        Ok(Self { table, shift })
    }
    /// 返回借用的 `u32` 项数量；工作区永不增长。
    pub fn table_len(&self) -> usize {
        self.table.len()
    }
    /// 使用与编码相同的解析器与发射器统计精确字节数。
    pub fn encoded_len(&mut self, input: &[u8]) -> Result<usize, Lz4Error> {
        Lz4.validate_len(input.len())?;
        let mut emitter = Emitter::count();
        self.emit(input, &mut emitter)?;
        Ok(emitter.position)
    }
    /// 先统计再写入；出错时保持输出不变，成功时保留输出后缀。
    ///
    /// 工作区内容只是草稿，即使输出不足也可能改变。
    pub fn encode_into(&mut self, input: &[u8], output: &mut [u8]) -> Result<usize, Lz4Error> {
        let len = self.encoded_len(input)?;
        if output.len() < len {
            return Err(Lz4Error::OutputTooSmall {
                needed: len,
                available: output.len(),
            });
        }
        self.emit(
            input,
            &mut Emitter {
                output: Some(&mut output[..len]),
                position: 0,
            },
        )
        .expect("validated LZ4 encoding");
        Ok(len)
    }
    /// 用 4 字节字面量计算哈希表索引。
    ///
    /// # 参数
    /// - `input`: 完整输入数据。
    /// - `position`: 当前读取位置，其后必须有至少 4 个字节。
    ///
    /// # 返回值
    /// 返回落在当前哈希表范围内的索引。
    fn hash(&self, input: &[u8], position: usize) -> usize {
        let word = u32::from_le_bytes(
            input[position..position + 4]
                .try_into()
                .expect("LZ4 search bounds"),
        );
        (word.wrapping_mul(2654435761) >> self.shift) as usize
    }
    /// 重置哈希表并扫描输入，发射由字面量与匹配组成的序列。
    ///
    /// # 参数
    /// - `input`: 待编码的原始字节。
    /// - `emitter`: 目标字节发射器。
    ///
    /// # 错误
    /// 发射器写入失败时返回 `BufferError`。
    fn emit(&mut self, input: &[u8], emitter: &mut Emitter<'_>) -> Result<(), BufferError> {
        self.table.fill(0);
        let mut anchor = 0;
        let mut position = 0;
        if let Some(last_match_start) = input.len().checked_sub(12) {
            while position <= last_match_start {
                let hash = self.hash(input, position);
                let previous = self.table[hash];
                self.table[hash] = position as u32 + 1;
                let Some(source) = previous.checked_sub(1) else {
                    position += 1;
                    continue;
                };
                let mut source = source as usize;
                let distance = position - source;
                if distance > u16::MAX as usize
                    || input[source..source + 4] != input[position..position + 4]
                {
                    position += 1;
                    continue;
                }
                let mut len = 4;
                while position > anchor && source > 0 && input[position - 1] == input[source - 1] {
                    position -= 1;
                    source -= 1;
                    len += 1;
                }
                while position + len < input.len() - 5
                    && input[source + len] == input[position + len]
                {
                    len += 1;
                }
                Self::sequence(
                    emitter,
                    &input[anchor..position],
                    Some((distance as u16, len)),
                )?;
                position += len;
                anchor = position;
                for index in position - 2..position {
                    let hash = self.hash(input, index);
                    self.table[hash] = index as u32 + 1;
                }
            }
        }
        Self::sequence(emitter, &input[anchor..], None)
    }
    /// 发射一个 LZ4 序列的控制字节、扩展长度、字面量与可选的匹配偏移。
    ///
    /// # 参数
    /// - `emitter`: 目标字节发射器。
    /// - `literals`: 要发射的字面量切片。
    /// - `matched`: 可选的 `(偏移, 总匹配长度)` 匹配信息。
    ///
    /// # 错误
    /// 发射器写入失败时返回 `BufferError`。
    fn sequence(
        emitter: &mut Emitter<'_>,
        literals: &[u8],
        matched: Option<(u16, usize)>,
    ) -> Result<(), BufferError> {
        let len = matched.map_or(0, |(_, len)| len - 4);
        emitter.put(&[((literals.len().min(15) as u8) << 4) | len.min(15) as u8])?;
        Self::length(emitter, literals.len())?;
        emitter.put(literals)?;
        if let Some((distance, _)) = matched {
            emitter.put(&distance.to_le_bytes())?;
            Self::length(emitter, len)?;
        }
        Ok(())
    }
    /// 当长度至少为 15 时，发射溢出所需的额外长度字节。
    ///
    /// # 参数
    /// - `emitter`: 目标字节发射器。
    /// - `len`: 待编码的长度值。
    ///
    /// # 错误
    /// 发射器写入失败时返回 `BufferError`。
    fn length(emitter: &mut Emitter<'_>, len: usize) -> Result<(), BufferError> {
        if let Some(mut remaining) = len.checked_sub(15) {
            while remaining >= 255 {
                emitter.put(&[255])?;
                remaining -= 255;
            }
            emitter.put(&[remaining as u8])?;
        }
        Ok(())
    }
}
