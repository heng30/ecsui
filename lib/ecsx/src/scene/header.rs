pub(crate) struct VectorChunkHeader;

impl VectorChunkHeader {
    /// `VECTOR` 分块头部的魔数字节。
    pub(crate) const MAGIC: u8 = 0x03;
    /// `VECTOR` 分块头部的字节长度（魔数、版本、缩放、标志各 1 字节，加 4 字节 CRC32）。
    pub(crate) const SIZE: usize = 8;
}
