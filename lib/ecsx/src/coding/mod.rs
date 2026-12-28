//! 有界媒体样本编解码器，输出由调用方持有。
//!
//! 样本流不包含文件头、几何信息、颜色描述或 CRC。
//! 媒体记录与解码单元边界承载这些独立契约。

/// 单个存储编码配置的开放标识符。
///
/// 未知值仍可表示，以便原样保留不透明负载。
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodingId(u16);

impl CodingId {
    /// 原始未编码样本的编码 ID。
    pub const RAW: Self = Self(0);
    /// RGB/RGBA 像素编码的编码 ID。
    pub const PIXEL: Self = Self(1);
    /// 游程编码（RLE）的编码 ID。
    pub const RLE: Self = Self(2);
    /// LZ4 块编码的编码 ID。
    pub const LZ4: Self = Self(3);
    /// 可逆频率编码的编码 ID。
    pub const FREQUENCY_REVERSIBLE: Self = Self(4);
    /// 量化频率编码的编码 ID。
    pub const FREQUENCY_QUANTIZED: Self = Self(5);
    /// 帧间增量编码的编码 ID。
    pub const FRAME_DELTA: Self = Self(6);

    /// 用原始 16 位值构造编码 ID，不做合法性校验。
    ///
    /// # 参数
    /// - `value`: 原始 16 位编码值。
    ///
    /// # 返回值
    /// 与 `value` 一一对应的编码 ID。
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// 返回编码 ID 的原始 16 位值。
    pub const fn raw(self) -> u16 {
        self.0
    }
}

impl From<u16> for CodingId {
    /// 将原始 16 位值转换为编码 ID。
    ///
    /// # 参数
    /// - `value`: 原始 16 位编码值。
    fn from(value: u16) -> Self {
        Self::new(value)
    }
}

impl From<CodingId> for u16 {
    /// 将编码 ID 转换为原始 16 位值。
    ///
    /// # 参数
    /// - `value`: 要取出原始值的编码 ID。
    fn from(value: CodingId) -> Self {
        value.raw()
    }
}

mod buffer;
mod frame_delta;
mod frequency;
mod lz4;
mod pixel;
mod rle;
pub use crate::media::coding::{CodingRecord, CodingTable, CodingTableError};
pub use frame_delta::{
    FrameDelta, FrameDeltaDecodePlan, FrameDeltaError, FrameDeltaKernel, ScalarFrameDelta,
};
pub use frequency::{Frequency, FrequencyDecodePlan, FrequencyError, FrequencyGeometry};
pub use lz4::{Lz4, Lz4DecodePlan, Lz4Encoder, Lz4Error};
pub use pixel::{Pixel, PixelDecodePlan, PixelError};
pub use rle::{Rle, RleDecodePlan, RleError};

#[cfg(test)]
mod id_tests {
    use super::CodingId;

    /// 验证编码 ID 保留未知数值并原样返回。
    #[test]
    fn retains_unknown_values() {
        assert_eq!(CodingId::RAW.raw(), 0);
        assert_eq!(CodingId::new(0xbeef).raw(), 0xbeef);
    }
}
