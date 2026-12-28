/// MIRX 负载预检使用的分配与集合上限。
///
/// 各项上限在每次负载解码时独立生效。值为零表示禁用该资源，供需要更严格配置的调用方使用。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PayloadLimits {
    max_decoded_bytes: usize,
    max_raster_groups: u32,
    max_raster_units: u32,
    max_raster_work: u64,
    max_font_glyphs: u32,
    max_font_cmap_entries: u32,
    max_font_representations: u32,
    max_font_shaping_bytes: usize,
    max_scene_ops: u32,
    max_positioned_glyphs: u32,
    max_path_commands: u32,
    max_gradient_stops: u32,
    max_dash_elements: u32,
    max_string_bytes: usize,
    max_meta_entries: u32,
    max_meta_bytes: usize,
    max_frame_records: u32,
    max_palette_colors: u32,
}

impl PayloadLimits {
    /// 面向资源受限的嵌入式目标的默认上限。
    pub const EMBEDDED: Self = Self {
        max_decoded_bytes: 128 * 1024,
        max_raster_groups: 1_024,
        max_raster_units: 65_535,
        max_raster_work: 16 * 1024 * 1024,
        max_font_glyphs: 4_096,
        max_font_cmap_entries: 16_384,
        max_font_representations: 64,
        max_font_shaping_bytes: 512 * 1024,
        max_scene_ops: 4_096,
        max_positioned_glyphs: 65_535,
        max_path_commands: 16_384,
        max_gradient_stops: 4_096,
        max_dash_elements: 4_096,
        max_string_bytes: 64 * 1024,
        max_meta_entries: 1_024,
        max_meta_bytes: 64 * 1024,
        max_frame_records: 4_096,
        max_palette_colors: 256,
    };

    /// 面向显式宿主侧工具的更宽松上限。
    pub const HOST: Self = Self {
        max_decoded_bytes: 64 * 1024 * 1024,
        max_raster_groups: 65_535,
        max_raster_units: 16 * 1024 * 1024,
        max_raster_work: 1024 * 1024 * 1024,
        max_font_glyphs: 65_535,
        max_font_cmap_entries: 1_000_000,
        max_font_representations: 1_024,
        max_font_shaping_bytes: 64 * 1024 * 1024,
        max_scene_ops: 1_000_000,
        max_positioned_glyphs: 16 * 1024 * 1024,
        max_path_commands: 4_000_000,
        max_gradient_stops: 1_000_000,
        max_dash_elements: 1_000_000,
        max_string_bytes: 16 * 1024 * 1024,
        max_meta_entries: 65_535,
        max_meta_bytes: 64 * 1024 * 1024,
        max_frame_records: 65_535,
        max_palette_colors: 1_000_000,
    };

    /// 创建使用嵌入式配置的上限集合。
    pub const fn new() -> Self {
        Self::EMBEDDED
    }

    /// 解码后的分配字节上限；编码光栅会将其应用于单个紧凑单元。
    pub const fn max_decoded_bytes(self) -> usize {
        self.max_decoded_bytes
    }

    /// 允许的光栅组总数上限，包含隐式的整表面分组。
    pub const fn max_raster_groups(self) -> u32 {
        self.max_raster_groups
    }
    /// 设置最大光栅组数并返回更新后的上限集合。
    pub const fn with_max_raster_groups(mut self, value: u32) -> Self {
        self.max_raster_groups = value;
        self
    }
    /// 已接纳分组与表面中存储的光栅单元总数上限。
    pub const fn max_raster_units(self) -> u32 {
        self.max_raster_units
    }
    /// 设置最大光栅单元总数并返回更新后的上限集合。
    pub const fn with_max_raster_units(mut self, value: u32) -> Self {
        self.max_raster_units = value;
        self
    }
    /// 保守估计的光栅解析、覆盖率、语法与校验和工作量上限。
    /// 常规元数据打开过程先于该预算执行。
    pub const fn max_raster_work(self) -> u64 {
        self.max_raster_work
    }
    /// 设置光栅工作量上限并返回更新后的上限集合。
    pub const fn with_max_raster_work(mut self, value: u64) -> Self {
        self.max_raster_work = value;
        self
    }

    /// 设置解码后分配字节上限并返回更新后的上限集合。
    pub const fn with_max_decoded_bytes(mut self, value: usize) -> Self {
        self.max_decoded_bytes = value;
        self
    }

    /// 返回单个字体允许的字形数量上限。
    pub const fn max_font_glyphs(self) -> u32 {
        self.max_font_glyphs
    }

    /// 设置字体字形数量上限并返回更新后的上限集合。
    pub const fn with_max_font_glyphs(mut self, value: u32) -> Self {
        self.max_font_glyphs = value;
        self
    }

    /// 返回字体 cmap 条目数量上限。
    pub const fn max_font_cmap_entries(self) -> u32 {
        self.max_font_cmap_entries
    }

    /// 设置字体 cmap 条目数量上限并返回更新后的上限集合。
    pub const fn with_max_font_cmap_entries(mut self, value: u32) -> Self {
        self.max_font_cmap_entries = value;
        self
    }

    /// 限制表示表解析与两两重复检查的数量。
    pub const fn max_font_representations(self) -> u32 {
        self.max_font_representations
    }

    /// 设置字体表示数量上限并返回更新后的上限集合。
    pub const fn with_max_font_representations(mut self, value: u32) -> Self {
        self.max_font_representations = value;
        self
    }

    /// 返回字体整形过程的字节上限。
    pub const fn max_font_shaping_bytes(self) -> usize {
        self.max_font_shaping_bytes
    }

    /// 设置字体整形字节上限并返回更新后的上限集合。
    pub const fn with_max_font_shaping_bytes(mut self, value: usize) -> Self {
        self.max_font_shaping_bytes = value;
        self
    }

    /// 返回场景操作数量上限。
    pub const fn max_scene_ops(self) -> u32 {
        self.max_scene_ops
    }

    /// 设置场景操作数量上限并返回更新后的上限集合。
    pub const fn with_max_scene_ops(mut self, value: u32) -> Self {
        self.max_scene_ops = value;
        self
    }

    /// 返回带定位字形的数量上限。
    pub const fn max_positioned_glyphs(self) -> u32 {
        self.max_positioned_glyphs
    }

    /// 设置带定位字形数量上限并返回更新后的上限集合。
    pub const fn with_max_positioned_glyphs(mut self, value: u32) -> Self {
        self.max_positioned_glyphs = value;
        self
    }

    /// 返回路径命令数量上限。
    pub const fn max_path_commands(self) -> u32 {
        self.max_path_commands
    }

    /// 设置路径命令数量上限并返回更新后的上限集合。
    pub const fn with_max_path_commands(mut self, value: u32) -> Self {
        self.max_path_commands = value;
        self
    }

    /// 返回渐变色标数量上限。
    pub const fn max_gradient_stops(self) -> u32 {
        self.max_gradient_stops
    }

    /// 设置渐变色标数量上限并返回更新后的上限集合。
    pub const fn with_max_gradient_stops(mut self, value: u32) -> Self {
        self.max_gradient_stops = value;
        self
    }

    /// 返回虚线元素数量上限。
    pub const fn max_dash_elements(self) -> u32 {
        self.max_dash_elements
    }

    /// 设置虚线元素数量上限并返回更新后的上限集合。
    pub const fn with_max_dash_elements(mut self, value: u32) -> Self {
        self.max_dash_elements = value;
        self
    }

    /// 返回单个字符串的字节上限。
    pub const fn max_string_bytes(self) -> usize {
        self.max_string_bytes
    }

    /// 设置字符串字节上限并返回更新后的上限集合。
    pub const fn with_max_string_bytes(mut self, value: usize) -> Self {
        self.max_string_bytes = value;
        self
    }

    /// 返回元数据条目数量上限。
    pub const fn max_meta_entries(self) -> u32 {
        self.max_meta_entries
    }

    /// 设置元数据条目数量上限并返回更新后的上限集合。
    pub const fn with_max_meta_entries(mut self, value: u32) -> Self {
        self.max_meta_entries = value;
        self
    }

    /// 返回元数据总字节数上限。
    pub const fn max_meta_bytes(self) -> usize {
        self.max_meta_bytes
    }

    /// 设置元数据字节上限并返回更新后的上限集合。
    pub const fn with_max_meta_bytes(mut self, value: usize) -> Self {
        self.max_meta_bytes = value;
        self
    }

    /// 返回帧记录数量上限。
    pub const fn max_frame_records(self) -> u32 {
        self.max_frame_records
    }

    /// 设置帧记录数量上限并返回更新后的上限集合。
    pub const fn with_max_frame_records(mut self, value: u32) -> Self {
        self.max_frame_records = value;
        self
    }

    /// 返回调色板颜色数量上限。
    pub const fn max_palette_colors(self) -> u32 {
        self.max_palette_colors
    }

    /// 设置调色板颜色数量上限并返回更新后的上限集合。
    pub const fn with_max_palette_colors(mut self, value: u32) -> Self {
        self.max_palette_colors = value;
        self
    }
}

impl Default for PayloadLimits {
    /// 返回嵌入式配置的默认上限。
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证各预设配置的取值与公布的资源上限一致。
    #[test]
    fn profiles_match_the_published_resource_bounds() {
        let embedded = PayloadLimits::EMBEDDED;
        assert_eq!(embedded.max_decoded_bytes(), 131_072);
        assert_eq!(embedded.max_raster_groups(), 1_024);
        assert_eq!(embedded.max_raster_units(), 65_535);
        assert_eq!(embedded.max_raster_work(), 16_777_216);
        assert_eq!(embedded.max_font_glyphs(), 4_096);
        assert_eq!(embedded.max_font_cmap_entries(), 16_384);
        assert_eq!(embedded.max_font_representations(), 64);
        assert_eq!(embedded.max_font_shaping_bytes(), 524_288);
        assert_eq!(embedded.max_scene_ops(), 4_096);
        assert_eq!(embedded.max_positioned_glyphs(), 65_535);
        assert_eq!(embedded.max_path_commands(), 16_384);
        assert_eq!(embedded.max_gradient_stops(), 4_096);
        assert_eq!(embedded.max_dash_elements(), 4_096);
        assert_eq!(embedded.max_string_bytes(), 65_536);
        assert_eq!(embedded.max_meta_entries(), 1_024);
        assert_eq!(embedded.max_meta_bytes(), 65_536);
        assert_eq!(embedded.max_frame_records(), 4_096);
        assert_eq!(embedded.max_palette_colors(), 256);

        let host = PayloadLimits::HOST;
        assert_eq!(host.max_decoded_bytes(), 67_108_864);
        assert_eq!(host.max_raster_groups(), 65_535);
        assert_eq!(host.max_raster_units(), 16_777_216);
        assert_eq!(host.max_raster_work(), 1_073_741_824);
        assert_eq!(host.max_font_glyphs(), 65_535);
        assert_eq!(host.max_font_cmap_entries(), 1_000_000);
        assert_eq!(host.max_font_representations(), 1_024);
        assert_eq!(host.max_font_shaping_bytes(), 67_108_864);
        assert_eq!(host.max_scene_ops(), 1_000_000);
        assert_eq!(host.max_positioned_glyphs(), 16_777_216);
        assert_eq!(host.max_path_commands(), 4_000_000);
        assert_eq!(host.max_gradient_stops(), 1_000_000);
        assert_eq!(host.max_dash_elements(), 1_000_000);
        assert_eq!(host.max_string_bytes(), 16_777_216);
        assert_eq!(host.max_meta_entries(), 65_535);
        assert_eq!(host.max_meta_bytes(), 67_108_864);
        assert_eq!(host.max_frame_records(), 65_535);
        assert_eq!(host.max_palette_colors(), 1_000_000);
    }

    /// 验证默认配置等于嵌入式预设。
    #[test]
    fn default_is_the_embedded_profile() {
        assert_eq!(PayloadLimits::new(), PayloadLimits::EMBEDDED);
        assert_eq!(PayloadLimits::default(), PayloadLimits::EMBEDDED);
    }

    /// 验证每个上限的 builder 方法生效且接受零值。
    #[test]
    fn custom_profile_builders_cover_every_bound_and_accept_zero() {
        let limits = PayloadLimits::HOST
            .with_max_decoded_bytes(0)
            .with_max_raster_groups(0)
            .with_max_raster_units(0)
            .with_max_raster_work(0)
            .with_max_font_glyphs(1)
            .with_max_font_cmap_entries(11)
            .with_max_font_representations(0)
            .with_max_font_shaping_bytes(12)
            .with_max_scene_ops(2)
            .with_max_path_commands(3)
            .with_max_gradient_stops(4)
            .with_max_dash_elements(5)
            .with_max_string_bytes(6)
            .with_max_meta_entries(7)
            .with_max_meta_bytes(8)
            .with_max_frame_records(9)
            .with_max_palette_colors(10);

        assert_eq!(limits.max_decoded_bytes(), 0);
        assert_eq!(limits.max_raster_groups(), 0);
        assert_eq!(limits.max_raster_units(), 0);
        assert_eq!(limits.max_raster_work(), 0);
        assert_eq!(limits.max_font_glyphs(), 1);
        assert_eq!(limits.max_font_cmap_entries(), 11);
        assert_eq!(limits.max_font_representations(), 0);
        assert_eq!(limits.max_font_shaping_bytes(), 12);
        assert_eq!(limits.max_scene_ops(), 2);
        assert_eq!(limits.max_path_commands(), 3);
        assert_eq!(limits.max_gradient_stops(), 4);
        assert_eq!(limits.max_dash_elements(), 5);
        assert_eq!(limits.max_string_bytes(), 6);
        assert_eq!(limits.max_meta_entries(), 7);
        assert_eq!(limits.max_meta_bytes(), 8);
        assert_eq!(limits.max_frame_records(), 9);
        assert_eq!(limits.max_palette_colors(), 10);
    }
}
