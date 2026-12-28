use super::SampleLayout;

macro_rules! open_color_value {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(u8);

        impl $name {
            pub const fn new(value: u8) -> Self {
                Self(value)
            }

            pub const fn raw(self) -> u8 {
                self.0
            }
        }

        impl From<u8> for $name {
            fn from(value: u8) -> Self {
                Self::new(value)
            }
        }

        impl From<$name> for u8 {
            fn from(value: $name) -> Self {
                value.raw()
            }
        }
    };
}

open_color_value!(/// 开放式色彩原色标识符。
                  ColorPrimaries);

impl ColorPrimaries {
    /// 未指定色彩原色（线格式取值 `0`）。
    pub const UNSPECIFIED: Self = Self(0);
    /// ITU-R BT.709 色彩原色（线格式取值 `1`）。
    pub const BT709: Self = Self(1);
    /// ITU-R BT.470M 色彩原色（线格式取值 `2`）。
    pub const BT470_M: Self = Self(2);
    /// ITU-R BT.470BG 色彩原色（线格式取值 `3`）。
    pub const BT470_BG: Self = Self(3);
    /// SMPTE 170M / BT.601 525 线色彩原色（线格式取值 `4`）。
    pub const BT601_525: Self = Self(4);
    /// BT.601 625 线色彩原色（线格式取值 `5`）。
    pub const BT601_625: Self = Self(5);
    /// ITU-R BT.2020 色彩原色（线格式取值 `6`）。
    pub const BT2020: Self = Self(6);
    /// Display P3 色彩原色（线格式取值 `7`）。
    pub const DISPLAY_P3: Self = Self(7);
    /// Adobe RGB 色彩原色（线格式取值 `8`）。
    pub const ADOBE_RGB: Self = Self(8);
}

open_color_value!(/// 开放式传输函数标识符。
                  TransferFunction);

impl TransferFunction {
    /// 未指定传输函数（线格式取值 `0`）。
    pub const UNSPECIFIED: Self = Self(0);
    /// 线性光传输（线格式取值 `1`）。
    pub const LINEAR: Self = Self(1);
    /// sRGB 传递函数（线格式取值 `2`）。
    pub const SRGB: Self = Self(2);
    /// Gamma 2.2 传输函数（线格式取值 `3`）。
    pub const GAMMA_22: Self = Self(3);
    /// ITU-R BT.709 传输函数（线格式取值 `4`）。
    pub const BT709: Self = Self(4);
    /// SMPTE ST 2084 PQ 传输函数（线格式取值 `5`）。
    pub const PQ: Self = Self(5);
    /// ARIB STD-B67 HLG 传输函数（线格式取值 `6`）。
    pub const HLG: Self = Self(6);
}

open_color_value!(/// 开放式色彩矩阵标识符。
                  ColorMatrix);

impl ColorMatrix {
    /// 未指定色彩矩阵（线格式取值 `0`）。
    pub const UNSPECIFIED: Self = Self(0);
    /// 单位矩阵，适用于非 YUV 样本（线格式取值 `1`）。
    pub const IDENTITY: Self = Self(1);
    /// BT.601 色彩矩阵（线格式取值 `2`）。
    pub const BT601: Self = Self(2);
    /// BT.709 色彩矩阵（线格式取值 `3`）。
    pub const BT709: Self = Self(3);
    /// BT.2020 非恒定亮度矩阵（线格式取值 `4`）。
    pub const BT2020_NCL: Self = Self(4);
    /// YCgCo 色彩矩阵（线格式取值 `5`）。
    pub const YCGCO: Self = Self(5);
}

open_color_value!(/// 开放式信号范围标识符。
                  ColorRange);

impl ColorRange {
    /// 未指定信号范围（线格式取值 `0`）。
    pub const UNSPECIFIED: Self = Self(0);
    /// 全范围（线格式取值 `1`）。
    pub const FULL: Self = Self(1);
    /// 有限范围（线格式取值 `2`）。
    pub const LIMITED: Self = Self(2);
}

open_color_value!(/// 开放式色度采样位置标识符。
                  ChromaSiting);

impl ChromaSiting {
    /// 无色度采样偏移（线格式取值 `0`）。
    pub const NONE: Self = Self(0);
    /// 左侧采样位置（线格式取值 `1`）。
    pub const LEFT: Self = Self(1);
    /// 居中采样位置（线格式取值 `2`）。
    pub const CENTER: Self = Self(2);
    /// 左上采样位置（线格式取值 `3`）。
    pub const TOP_LEFT: Self = Self(3);
    /// 顶部采样位置（线格式取值 `4`）。
    pub const TOP: Self = Self(4);
    /// 左下采样位置（线格式取值 `5`）。
    pub const BOTTOM_LEFT: Self = Self(5);
    /// 底部采样位置（线格式取值 `6`）。
    pub const BOTTOM: Self = Self(6);
}

/// 独立于采样打包方式和字节编码的颜色解释。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ColorDescription {
    primaries: ColorPrimaries,
    transfer: TransferFunction,
    matrix: ColorMatrix,
    range: ColorRange,
    chroma_siting: ChromaSiting,
    profile_id: u16,
}

impl ColorDescription {
    /// 不含颜色通道。这是仅 alpha 布局的规范描述。
    pub const NONE: Self = Self::new(
        ColorPrimaries::UNSPECIFIED,
        TransferFunction::UNSPECIFIED,
        ColorMatrix::UNSPECIFIED,
        ColorRange::UNSPECIFIED,
        ChromaSiting::NONE,
        0,
    );

    /// 全范围 sRGB 样本，使用 BT.709 原色。
    pub const SRGB: Self = Self::new(
        ColorPrimaries::BT709,
        TransferFunction::SRGB,
        ColorMatrix::IDENTITY,
        ColorRange::FULL,
        ChromaSiting::NONE,
        0,
    );

    /// 有限范围 BT.709 YUV，带左侧采样的 4:2:0 色度。
    pub const BT709_YUV_LIMITED: Self = Self::new(
        ColorPrimaries::BT709,
        TransferFunction::BT709,
        ColorMatrix::BT709,
        ColorRange::LIMITED,
        ChromaSiting::LEFT,
        0,
    );

    /// 根据各颜色描述字段构造颜色描述。
    ///
    /// # 参数
    /// - `primaries`: 色彩原色标识
    /// - `transfer`: 传输函数标识
    /// - `matrix`: 色彩矩阵标识
    /// - `range`: 信号范围标识
    /// - `chroma_siting`: 色度采样位置标识
    /// - `profile_id`: 外部色彩配置 ID，`0` 表示未指定
    ///
    /// # 返回值
    /// 包含上述字段的颜色描述。
    pub const fn new(
        primaries: ColorPrimaries,
        transfer: TransferFunction,
        matrix: ColorMatrix,
        range: ColorRange,
        chroma_siting: ChromaSiting,
        profile_id: u16,
    ) -> Self {
        Self {
            primaries,
            transfer,
            matrix,
            range,
            chroma_siting,
            profile_id,
        }
    }

    /// 返回色彩原色标识。
    pub const fn primaries(self) -> ColorPrimaries {
        self.primaries
    }

    /// 返回传输函数标识。
    pub const fn transfer(self) -> TransferFunction {
        self.transfer
    }

    /// 返回色彩矩阵标识。
    pub const fn matrix(self) -> ColorMatrix {
        self.matrix
    }

    /// 返回信号范围标识。
    pub const fn range(self) -> ColorRange {
        self.range
    }

    /// 返回色度采样位置标识。
    pub const fn chroma_siting(self) -> ChromaSiting {
        self.chroma_siting
    }

    /// 返回外部色彩配置 ID。
    pub const fn profile_id(self) -> u16 {
        self.profile_id
    }

    /// 返回替换了 `profile_id` 的新颜色描述。
    pub const fn with_profile_id(mut self, profile_id: u16) -> Self {
        self.profile_id = profile_id;
        self
    }

    /// 按已知采样布局校验该颜色解释的合法性。
    ///
    /// # 参数
    /// - `layout`: 解码后的采样布局
    ///
    /// # 返回值
    /// 颜色解释与布局兼容时返回 `Ok(())`。
    ///
    /// # 错误
    /// 未知布局返回 `UnknownSampleLayout`；仅 alpha 布局携带颜色通道返回
    /// `UnexpectedColorChannels`；缺少原色/传输/范围/矩阵/色度采样位置分别返回
    /// 对应错误；非 YUV 布局出现非单位矩阵、非全范围或非零色度采样位置返回对应错误。
    pub fn validate_for(self, layout: SampleLayout) -> Result<(), ColorDescriptionError> {
        if !layout.is_known() {
            return Err(ColorDescriptionError::UnknownSampleLayout(layout));
        }
        if layout.is_alpha() {
            return if self == Self::NONE {
                Ok(())
            } else {
                Err(ColorDescriptionError::UnexpectedColorChannels)
            };
        }
        if self.primaries == ColorPrimaries::UNSPECIFIED {
            return Err(ColorDescriptionError::MissingPrimaries);
        }
        if self.transfer == TransferFunction::UNSPECIFIED {
            return Err(ColorDescriptionError::MissingTransfer);
        }
        if self.range == ColorRange::UNSPECIFIED {
            return Err(ColorDescriptionError::MissingRange);
        }

        if layout.is_yuv() {
            if self.matrix == ColorMatrix::UNSPECIFIED || self.matrix == ColorMatrix::IDENTITY {
                return Err(ColorDescriptionError::MissingYuvMatrix);
            }
            if self.chroma_siting == ChromaSiting::NONE {
                return Err(ColorDescriptionError::MissingChromaSiting);
            }
        } else {
            if self.matrix != ColorMatrix::IDENTITY {
                return Err(ColorDescriptionError::UnexpectedColorMatrix);
            }
            if self.range != ColorRange::FULL {
                return Err(ColorDescriptionError::UnexpectedColorRange);
            }
            if self.chroma_siting != ChromaSiting::NONE {
                return Err(ColorDescriptionError::UnexpectedChromaSiting);
            }
        }
        Ok(())
    }
}

/// 颜色描述与解码采样布局的无效配对。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ColorDescriptionError {
    UnknownSampleLayout(SampleLayout),
    UnexpectedColorChannels,
    MissingPrimaries,
    MissingTransfer,
    MissingRange,
    MissingYuvMatrix,
    MissingChromaSiting,
    UnexpectedColorMatrix,
    UnexpectedColorRange,
    UnexpectedChromaSiting,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证常见 RGB 与索引布局使用显式 sRGB 描述。
    #[test]
    fn common_rgb_and_indexed_layouts_use_explicit_srgb() {
        for layout in [
            SampleLayout::RGB565,
            SampleLayout::RGB888,
            SampleLayout::RGBA8888,
            SampleLayout::I4,
            SampleLayout::L8,
        ] {
            assert_eq!(ColorDescription::SRGB.validate_for(layout), Ok(()));
        }
        assert_eq!(
            ColorDescription::NONE.validate_for(SampleLayout::RGBA8888),
            Err(ColorDescriptionError::MissingPrimaries)
        );
    }

    /// 验证仅 alpha 布局不具有颜色解释。
    #[test]
    fn alpha_layouts_have_no_color_interpretation() {
        assert_eq!(
            ColorDescription::NONE.validate_for(SampleLayout::A4),
            Ok(())
        );
        assert_eq!(
            ColorDescription::SRGB.validate_for(SampleLayout::A8),
            Err(ColorDescriptionError::UnexpectedColorChannels)
        );
    }

    /// 验证 YUV 布局不会自动推断矩阵、范围或色度采样位置。
    #[test]
    fn yuv_never_infers_matrix_range_or_chroma_siting() {
        assert_eq!(
            ColorDescription::SRGB.validate_for(SampleLayout::NV12),
            Err(ColorDescriptionError::MissingYuvMatrix)
        );

        let missing_range = ColorDescription::new(
            ColorPrimaries::BT709,
            TransferFunction::BT709,
            ColorMatrix::BT709,
            ColorRange::UNSPECIFIED,
            ChromaSiting::LEFT,
            0,
        );
        assert_eq!(
            missing_range.validate_for(SampleLayout::I420),
            Err(ColorDescriptionError::MissingRange)
        );

        let missing_siting = ColorDescription::new(
            ColorPrimaries::BT709,
            TransferFunction::BT709,
            ColorMatrix::BT709,
            ColorRange::LIMITED,
            ChromaSiting::NONE,
            0,
        );
        assert_eq!(
            missing_siting.validate_for(SampleLayout::P010),
            Err(ColorDescriptionError::MissingChromaSiting)
        );
        assert_eq!(
            ColorDescription::BT709_YUV_LIMITED.validate_for(SampleLayout::NV21),
            Ok(())
        );
    }

    /// 验证开放式枚举值与 `profile_id` 能原样往返。
    #[test]
    fn open_values_and_profile_id_round_trip() {
        let description = ColorDescription::new(
            ColorPrimaries::new(0x81),
            TransferFunction::new(0x82),
            ColorMatrix::new(0x83),
            ColorRange::new(0x84),
            ChromaSiting::new(0x85),
            0xbeef,
        );
        assert_eq!(description.primaries().raw(), 0x81);
        assert_eq!(description.transfer().raw(), 0x82);
        assert_eq!(description.matrix().raw(), 0x83);
        assert_eq!(description.range().raw(), 0x84);
        assert_eq!(description.chroma_siting().raw(), 0x85);
        assert_eq!(description.profile_id(), 0xbeef);
    }

    /// 验证未知布局可保留但不能通过类型化校验。
    #[test]
    fn unknown_layout_is_preservable_but_not_typed() {
        let unknown = SampleLayout::new(0x8001);
        assert_eq!(
            ColorDescription::SRGB.validate_for(unknown),
            Err(ColorDescriptionError::UnknownSampleLayout(unknown))
        );
    }
}
