/// 从字节切片中取出 `offset` 起长度为 `len` 的子切片，越界时返回 `None`。
///
/// # 参数
/// - `bytes`: 源字节切片。
/// - `offset`: 起始偏移。
/// - `len`: 要读取的字节数。
///
/// # 返回值
/// 范围完全在 `bytes` 内时返回对应子切片，否则返回 `None`（含偏移加法溢出）。
pub(crate) fn slice(bytes: &[u8], offset: usize, len: usize) -> Option<&[u8]> {
    let end = offset.checked_add(len)?;
    bytes.get(offset..end)
}

/// 从 `offset` 处读取一个小端 `u16`。
///
/// # 参数
/// - `bytes`: 源字节切片。
/// - `offset`: 起始偏移。
///
/// # 返回值
/// 剩余字节不少于 2 时返回解码得到的 `u16`，否则返回 `None`。
pub(crate) fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    let raw: [u8; 2] = slice(bytes, offset, 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(raw))
}

/// 从 `offset` 处读取一个小端 `u32`。
///
/// # 参数
/// - `bytes`: 源字节切片。
/// - `offset`: 起始偏移。
///
/// # 返回值
/// 剩余字节不少于 4 时返回解码得到的 `u32`，否则返回 `None`。
pub(crate) fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw: [u8; 4] = slice(bytes, offset, 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(raw))
}

/// 把小端 `u16` 写入 `offset` 处的两个字节。
///
/// # 参数
/// - `bytes`: 目标字节切片。
/// - `offset`: 起始偏移。
/// - `value`: 要写入的值。
///
/// # Panic
/// `offset + 2` 超出 `bytes` 长度时切片索引会 panic。
pub(crate) fn write_u16_le(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

/// 把小端 `u32` 写入 `offset` 处的四个字节。
///
/// # 参数
/// - `bytes`: 目标字节切片。
/// - `offset`: 起始偏移。
/// - `value`: 要写入的值。
///
/// # Panic
/// `offset + 4` 超出 `bytes` 长度时切片索引会 panic。
pub(crate) fn write_u32_le(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
