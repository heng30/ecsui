//! 反射式 CRC-32/IEEE（又名 CRC-32/ISO-HDLC）。
//! 多项式 `0xEDB88320`，初值 `0xFFFFFFFF`，输出异或 `0xFFFFFFFF`。
//! 用于 FLAT 与 CHUNK 文件头及带版本的负载封装；
//! 输出与 `crc32fast` 1.x 一致。

/// CRC-32 反射多项式 `0xEDB88320`。
const POLY: u32 = 0xEDB88320;

/// 预计算的 256 项 CRC-32 查找表，由 `build_table` 在编译期生成。
const TABLE: [u32; 256] = build_table();

/// 编译期生成 256 项 CRC-32 查找表。
const fn build_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0u32;
    while i < 256 {
        let mut crc = i;
        let mut bit = 0;
        while bit < 8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ POLY;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        t[i as usize] = crc;
        i += 1;
    }
    t
}

/// 计算给定字节切片的 CRC-32/IEEE 校验和。
///
/// # 参数
/// - `buf`: 待校验的字节切片。
///
/// # 返回值
/// CRC-32/IEEE 校验和。
pub fn compute(buf: &[u8]) -> u32 {
    let mut crc = Crc32::new();
    crc.update(buf);
    crc.finish()
}

pub(crate) struct Crc32(u32);

impl Crc32 {
    /// 创建初值为 `0xFFFFFFFF` 的流式 CRC-32 状态。
    pub(crate) const fn new() -> Self {
        Self(0xFFFF_FFFF)
    }

    /// 将一段字节喂入流式 CRC-32 状态。
    ///
    /// # 参数
    /// - `bytes`: 本次追加的字节切片。
    pub(crate) fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            let index = ((self.0 ^ u32::from(byte)) & 0xff) as usize;
            self.0 = (self.0 >> 8) ^ TABLE[index];
        }
    }

    /// 输出最终 CRC-32 校验和（对内部状态取反）。
    pub(crate) const fn finish(self) -> u32 {
        self.0 ^ 0xFFFF_FFFF
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证空缓冲区的 CRC-32 为 0。
    #[test]
    fn empty_buffer_is_zero() {
        assert_eq!(compute(&[]), 0);
    }

    /// 验证计算结果匹配标准 CRC-32/IEEE 已知测试向量。
    #[test]
    fn matches_known_vectors() {
        // 来自标准 CRC-32/IEEE 测试向量。
        assert_eq!(compute(b"123456789"), 0xCBF43926);
        assert_eq!(compute(b"a"), 0xE8B7BE43);
        assert_eq!(compute(b"abc"), 0x352441C2);
    }

    /// 验证流式更新结果与分段边界无关。
    #[test]
    fn streaming_is_independent_of_segment_boundaries() {
        let bytes = b"123456789";
        for split in 0..=bytes.len() {
            let mut crc = Crc32::new();
            crc.update(&bytes[..split]);
            crc.update(&[]);
            crc.update(&bytes[split..]);
            assert_eq!(crc.finish(), compute(bytes));
        }
    }

    /// 验证查找表首项、次项与末项的值。
    #[test]
    fn table_first_and_last_entries() {
        assert_eq!(TABLE[0], 0);
        assert_eq!(TABLE[1], 0x77073096);
        assert_eq!(TABLE[255], 0x2D02EF8D);
    }
}
