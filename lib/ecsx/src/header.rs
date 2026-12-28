#[cfg(test)]
use crate::error::ParseError;

/// MIRX 文件魔数，固定为 ASCII 字节序列 `MIRX`。
pub const MAGIC: [u8; 4] = *b"MIRX";

/// 当前 MIRX 主版本号。
pub const VERSION_MAJOR: u8 = 1;

/// 当前 MIRX 次版本号。
pub const VERSION_MINOR: u8 = 0;

/// 文件头固定长度（字节）。
pub const FILE_HEADER_LEN: usize = 8;
/// FLAT 布局头部长度（字节）。
pub const FLAT_HEADER_LEN: usize = 28;
/// CHUNK 布局文件头长度（字节）。
pub const CHUNK_FILE_HEADER_LEN: usize = 44;
/// CHUNK 表单项长度（字节）。
pub const CHUNK_TABLE_ENTRY_LEN: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Layout {
    Flat = 0x00,
    Chunk = 0x01,
}

impl Layout {
    /// 将原始字节解析为文件布局枚举。
    ///
    /// # 参数
    /// - `b`: 布局判别字节
    ///
    /// # 返回值
    /// `0x00` 返回 `Some(Layout::Flat)`，`0x01` 返回 `Some(Layout::Chunk)`，
    /// 其他值返回 `None`。
    pub const fn from_u8(b: u8) -> Option<Self> {
        Some(match b {
            0x00 => Self::Flat,
            0x01 => Self::Chunk,
            _ => return None,
        })
    }

    /// 返回文件布局的线格式判别字节。
    ///
    /// # 返回值
    /// `Flat` 返回 `0x00`，`Chunk` 返回 `0x01`。
    pub const fn to_u8(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHeader {
    pub version_major: u8,
    pub version_minor: u8,
    pub layout: Layout,
    pub flags: u8,
}

impl FileHeader {
    /// 从缓冲区解析并校验文件头。
    ///
    /// # 参数
    /// - `buf`: 以文件头开头的字节切片
    ///
    /// # 返回值
    /// 校验通过时返回解析得到的 `FileHeader`。
    ///
    /// # 错误
    /// 缓冲区不足返回 `ParseError::Truncated`；魔数不匹配返回 `BadMagic`；
    /// 版本不是当前受支持版本返回 `UnsupportedVersion`；未知布局返回
    /// `UnknownLayout`；保留标志位非零返回 `ReservedNonZero`。
    #[cfg(test)]
    pub fn parse(buf: &[u8]) -> Result<Self, ParseError> {
        if buf.len() < FILE_HEADER_LEN {
            return Err(ParseError::Truncated);
        }
        if buf[0..4] != MAGIC {
            return Err(ParseError::BadMagic);
        }
        let version_major = buf[4];
        let version_minor = buf[5];
        if version_major != VERSION_MAJOR || version_minor != VERSION_MINOR {
            return Err(ParseError::UnsupportedVersion {
                major: version_major,
                minor: version_minor,
            });
        }
        let layout = Layout::from_u8(buf[6]).ok_or(ParseError::UnknownLayout(buf[6]))?;
        let flags = buf[7];
        if flags != 0 {
            return Err(ParseError::ReservedNonZero);
        }
        Ok(Self {
            version_major,
            version_minor,
            layout,
            flags,
        })
    }

    /// 将文件头字段按线格式写入固定长度输出数组。
    ///
    /// # 参数
    /// - `out`: 长度恰好为 `FILE_HEADER_LEN` 的输出缓冲区，写入时覆盖全部字节
    pub fn write_into(&self, out: &mut [u8; FILE_HEADER_LEN]) {
        out[0..4].copy_from_slice(&MAGIC);
        out[4] = self.version_major;
        out[5] = self.version_minor;
        out[6] = self.layout.to_u8();
        out[7] = self.flags;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlatHeader {
    pub file: FileHeader,
    pub color_format: u8,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub header_crc32: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkFileHeader {
    pub file: FileHeader,
    pub chunk_count: u16,
    pub chunk_table_offset: u32,
    pub file_size: u32,
    pub primary_chunk_type: u16,
    pub primary_sample_layout: u16,
    pub primary_width: u32,
    pub primary_height: u32,
    pub primary_stride: u32,
    pub header_crc32: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkEntry {
    pub chunk_type: u16,
    pub chunk_flags: u16,
    pub chunk_offset: u32,
    pub chunk_size: u32,
}

impl ChunkEntry {
    /// 位 0 标记关键分块；未知的关键分块必须被拒绝。
    pub const FLAG_CRITICAL: u16 = 1 << 0;

    /// 判断该分块是否带有 `FLAG_CRITICAL` 标志。
    #[cfg(test)]
    pub(crate) const fn is_critical(&self) -> bool {
        self.chunk_flags & Self::FLAG_CRITICAL != 0
    }
}

pub mod chunk_type {
    /// 图像主数据分块的类型标识。
    pub const IMAGE: u16 = 0x0001;
    /// 帧序列分块的类型标识。
    pub const FRAMES: u16 = 0x0002;
    /// 矢量图形分块的类型标识。
    pub const VECTOR: u16 = 0x0003;
    /// 字体数据分块的类型标识。
    pub const FONT: u16 = 0x0004;
    /// `MRVM` 字节码模块负载分块的类型标识。
    pub const MODULE: u16 = 0x0005;
    /// 元数据分块的类型标识。
    pub const META: u16 = 0x0010;
    /// 调色板分块的类型标识。
    pub const PALETTE: u16 = 0x0080;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证解析最小 FLAT 前缀时各字段被正确读出。
    #[test]
    fn parse_minimal_flat_prefix() {
        let mut buf = [0u8; FILE_HEADER_LEN];
        buf[..4].copy_from_slice(&MAGIC);
        buf[4] = 1;
        buf[5] = 0;
        buf[6] = 0x00;
        buf[7] = 0;
        let header = FileHeader::parse(&buf).unwrap();
        assert_eq!(header.version_major, 1);
        assert_eq!(header.version_minor, 0);
        assert_eq!(header.layout, Layout::Flat);
        assert_eq!(header.flags, 0);
    }

    /// 验证长度不足的文件头被以 `Truncated` 拒绝。
    #[test]
    fn truncated_buffer_is_rejected() {
        assert_eq!(FileHeader::parse(&[]), Err(ParseError::Truncated));
        assert_eq!(FileHeader::parse(b"MI"), Err(ParseError::Truncated));
    }

    /// 验证魔数错误时返回 `BadMagic`。
    #[test]
    fn bad_magic_is_rejected() {
        let bad = [0u8; FILE_HEADER_LEN];
        assert_eq!(FileHeader::parse(&bad), Err(ParseError::BadMagic));
    }

    /// 验证主次版本不受支持时返回携带原值的 `UnsupportedVersion`。
    #[test]
    fn unsupported_major_version_is_rejected() {
        let mut buf = [0u8; FILE_HEADER_LEN];
        buf[..4].copy_from_slice(&MAGIC);
        buf[4] = 99;
        buf[5] = 0;
        buf[6] = 0x00;
        assert_eq!(
            FileHeader::parse(&buf),
            Err(ParseError::UnsupportedVersion {
                major: 99,
                minor: 0
            })
        );
    }

    /// 验证未知布局字节返回携带原始值的 `UnknownLayout`。
    #[test]
    fn unknown_layout_is_rejected() {
        let mut buf = [0u8; FILE_HEADER_LEN];
        buf[..4].copy_from_slice(&MAGIC);
        buf[4] = 1;
        buf[5] = 0;
        buf[6] = 0x42;
        assert_eq!(
            FileHeader::parse(&buf),
            Err(ParseError::UnknownLayout(0x42))
        );
    }

    /// 验证 `write_into` 写入后的头可被 `parse` 原样解析回来。
    #[test]
    fn write_then_parse_round_trips() {
        let h = FileHeader {
            version_major: 1,
            version_minor: 0,
            layout: Layout::Chunk,
            flags: 0,
        };
        let mut buf = [0u8; FILE_HEADER_LEN];
        h.write_into(&mut buf);
        assert_eq!(FileHeader::parse(&buf), Ok(h));
    }

    /// 验证分块条目的关键位标志判断。
    #[test]
    fn chunk_entry_critical_bit() {
        let plain = ChunkEntry {
            chunk_type: chunk_type::IMAGE,
            chunk_flags: 0,
            chunk_offset: 0,
            chunk_size: 0,
        };
        assert!(!plain.is_critical());
        let critical = ChunkEntry {
            chunk_flags: ChunkEntry::FLAG_CRITICAL,
            ..plain
        };
        assert!(critical.is_critical());
    }
}
