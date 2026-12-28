#[derive(Clone, Copy, Debug)]
pub(super) enum BufferError {
    SizeOverflow,
    Truncated { offset: usize },
}

pub(super) struct Cursor<'a> {
    bytes: &'a [u8],
    pub(super) position: usize,
}
impl<'a> Cursor<'a> {
    /// 在字节切片起始位置创建读取游标。
    ///
    /// # 参数
    /// - `bytes`: 待读取的原始字节切片。
    ///
    /// # 返回值
    /// 返回位置为 0 的游标。
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }
    /// 判断读取器是否已消费完所有字节。
    ///
    /// # 返回值
    /// 游标位于缓冲区末尾时返回 `true`。
    pub(super) fn is_empty(&self) -> bool {
        self.position == self.bytes.len()
    }
    /// 消费 `count` 个字节并返回对应切片。
    ///
    /// # 参数
    /// - `count`: 要消费的字节数。
    ///
    /// # 返回值
    /// 返回从当前位置开始的借用切片，并推进游标。
    ///
    /// # 错误
    /// 位置加法溢出时返回 `BufferError::SizeOverflow`；剩余字节不足时返回
    /// `BufferError::Truncated`。
    pub(super) fn take(&mut self, count: usize) -> Result<&'a [u8], BufferError> {
        let end = self
            .position
            .checked_add(count)
            .ok_or(BufferError::SizeOverflow)?;
        let bytes = self
            .bytes
            .get(self.position..end)
            .ok_or(BufferError::Truncated {
                offset: self.position,
            })?;
        self.position = end;
        Ok(bytes)
    }
    /// 消费并返回下一个字节。
    ///
    /// # 返回值
    /// 返回当前位置的字节值。
    ///
    /// # 错误
    /// 输入耗尽时返回 `BufferError::Truncated`；位置加法溢出时返回
    /// `BufferError::SizeOverflow`。
    pub(super) fn byte(&mut self) -> Result<u8, BufferError> {
        Ok(self.take(1)?[0])
    }
}

pub(super) struct Emitter<'a> {
    pub(super) output: Option<&'a mut [u8]>,
    pub(super) position: usize,
}
impl Emitter<'_> {
    /// 创建只统计字节数、不实际写出内容的发射器。
    ///
    /// # 返回值
    /// 返回不持有输出缓冲区且位置为 0 的发射器。
    pub(super) fn count() -> Self {
        Self {
            output: None,
            position: 0,
        }
    }
    /// 追加一段字节并推进写位置。
    ///
    /// # 参数
    /// - `bytes`: 要追加的字节切片。
    ///
    /// # 错误
    /// 写位置加法溢出时返回 `BufferError::SizeOverflow`。
    pub(super) fn put(&mut self, bytes: &[u8]) -> Result<(), BufferError> {
        let end = self
            .position
            .checked_add(bytes.len())
            .ok_or(BufferError::SizeOverflow)?;
        if let Some(output) = &mut self.output {
            output[self.position..end].copy_from_slice(bytes);
        }
        self.position = end;
        Ok(())
    }
}
