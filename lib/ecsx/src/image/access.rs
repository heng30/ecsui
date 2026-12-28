/// 已验证图像或帧源所支持的采样访问能力。
///
/// 能力描述的是已实现的操作，而不只是可表达的执行意图。未设置的能力必须视为不支持。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct AccessCapabilities(u8);

impl AccessCapabilities {
    /// 支持访问整个采样平面。
    const WHOLE: u8 = 1 << 0;
    /// 支持按行访问。
    const ROWS: u8 = 1 << 1;
    /// 支持按独立单元访问。
    const UNITS: u8 = 1 << 2;
    /// 支持按区域访问。
    const REGION: u8 = 1 << 3;
    /// 支持渐进式访问。
    const PROGRESSIVE: u8 = 1 << 4;
    /// 支持随机访问帧。
    const RANDOM_FRAME: u8 = 1 << 5;
    /// 支持直接借用底层存储。
    const DIRECT_BORROW: u8 = 1 << 6;
    /// 支持直接上传底层存储。
    const DIRECT_UPLOAD: u8 = 1 << 7;

    /// 构造 RAW 平面的访问能力集。
    ///
    /// # 参数
    /// - `has_linear_rows`: 平面是否具有线性行布局；为 `true` 时额外置位
    ///   `WHOLE`、`ROWS` 和 `REGION`
    ///
    /// # 返回值
    /// 始终包含 `DIRECT_BORROW` 的能力位图。
    pub(crate) const fn raw_surface(has_linear_rows: bool) -> Self {
        let mut bits = Self::DIRECT_BORROW;
        if has_linear_rows {
            bits |= Self::WHOLE | Self::ROWS | Self::REGION;
        }
        Self(bits)
    }

    /// 构造已编码图像的访问能力集。
    ///
    /// # 返回值
    /// 仅支持整幅与区域访问的能力位图。
    pub(crate) const fn encoded_image() -> Self {
        Self(Self::WHOLE | Self::REGION)
    }

    /// 构造编码图像组的访问能力集。
    ///
    /// # 参数
    /// - `has_independent_units`: 是否支持选择独立单元
    ///
    /// # 返回值
    /// 支持整幅与区域访问；`has_independent_units` 为 `true` 时额外支持单元访问。
    pub(crate) const fn encoded_group(has_independent_units: bool) -> Self {
        let mut bits = Self::WHOLE | Self::REGION;
        if has_independent_units {
            bits |= Self::UNITS;
        }
        Self(bits)
    }

    /// 构造帧序列源的访问能力集。
    ///
    /// # 返回值
    /// 支持整幅与随机帧访问的能力位图。
    pub(crate) const fn frames() -> Self {
        Self(Self::WHOLE | Self::RANDOM_FRAME)
    }

    /// 判断是否支持整幅访问。
    pub const fn supports_whole(self) -> bool {
        self.0 & Self::WHOLE != 0
    }

    /// 判断是否支持按行访问。
    pub const fn supports_rows(self) -> bool {
        self.0 & Self::ROWS != 0
    }

    /// 判断是否支持按独立单元访问。
    pub const fn supports_units(self) -> bool {
        self.0 & Self::UNITS != 0
    }

    /// 判断是否支持按区域访问。
    pub const fn supports_region(self) -> bool {
        self.0 & Self::REGION != 0
    }

    /// 判断是否支持渐进式访问。
    pub const fn supports_progressive(self) -> bool {
        self.0 & Self::PROGRESSIVE != 0
    }

    /// 判断是否支持随机帧访问。
    pub const fn supports_random_frame(self) -> bool {
        self.0 & Self::RANDOM_FRAME != 0
    }

    /// 判断是否支持直接借用底层存储。
    pub const fn supports_direct_borrow(self) -> bool {
        self.0 & Self::DIRECT_BORROW != 0
    }

    /// 判断是否支持直接上传底层存储。
    pub const fn supports_direct_upload(self) -> bool {
        self.0 & Self::DIRECT_UPLOAD != 0
    }
}

#[cfg(test)]
mod tests {
    use super::AccessCapabilities;

    /// 验证各构造函数不会声明尚未实现的能力。
    #[test]
    fn constructors_do_not_advertise_unimplemented_execution() {
        let raw = AccessCapabilities::raw_surface(true);
        assert!(raw.supports_whole());
        assert!(raw.supports_rows());
        assert!(raw.supports_region());
        assert!(raw.supports_direct_borrow());
        assert!(!raw.supports_units());
        assert!(!raw.supports_progressive());
        assert!(!raw.supports_random_frame());
        assert!(!raw.supports_direct_upload());

        let opaque = AccessCapabilities::raw_surface(false);
        assert!(opaque.supports_direct_borrow());
        assert!(!opaque.supports_whole());
        assert!(!opaque.supports_rows());
        assert!(!opaque.supports_region());

        let encoded = AccessCapabilities::encoded_group(true);
        assert!(encoded.supports_whole());
        assert!(encoded.supports_units());
        assert!(encoded.supports_region());
        assert!(!encoded.supports_rows());
        assert!(!encoded.supports_direct_borrow());
        assert!(!encoded.supports_direct_upload());

        let frames = AccessCapabilities::frames();
        assert!(frames.supports_whole());
        assert!(frames.supports_random_frame());
        assert!(!frames.supports_region());
    }
}
